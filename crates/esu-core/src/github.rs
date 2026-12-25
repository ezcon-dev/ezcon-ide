//! Tài khoản GitHub của từng dự án. Đăng nhập và token do GitHub CLI (`gh`) giữ; IDE chỉ biết tên tài khoản.
//! Lựa chọn nằm ở `.esu/local/config.json`, rồi được ghi vào cấu hình git của mỗi repo trong dự án,
//! nên terminal, Claude và các app khác cũng dùng đúng tài khoản đó.
use crate::git::{git, run};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const CONFIG: &str = ".esu/local/config.json";
const HOST: &str = "github.com";
/// File cấu hình do Esu ghi, nằm trong thư mục git của repo và được `config` nạp vào.
const OURS: &str = "esu-github";
/// Đặt ở đầu `config`, để những gì người dùng tự đặt cho repo vẫn thắng.
const INCLUDE: &str = "[include]\n\tpath = esu-github\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub login: String,
    /// Tài khoản mà git và `gh` dùng khi dự án không chọn gì.
    pub active: bool,
    pub works: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub account: String,
    /// Email ghi vào commit khi repo và cấu hình chung của máy chưa đặt riêng cho nó.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// Dấu trên file của Esu: đủ để biết nó còn đúng hay phải ghi lại.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    v: u8,
    root: PathBuf,
    gh: PathBuf,
    #[serde(flatten)]
    config: Config,
    urls: Vec<String>,
}

fn login(s: &str) -> bool {
    !s.is_empty() && s.len() <= 60 && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn gh() -> Option<PathBuf> {
    std::env::split_paths(&crate::rpc::search_path()).map(|d| d.join(crate::os::exe("gh"))).find(|p| p.is_absolute() && crate::os::runnable(p))
}

fn tool(gh: &Path) -> Command {
    let mut c = crate::os::command(gh);
    c.env("PATH", crate::rpc::search_path()).env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1").env_remove("GH_TOKEN").env_remove("GITHUB_TOKEN").stdin(Stdio::null());
    c
}

/// Các tài khoản github.com đã đăng nhập trong `gh`.
pub fn accounts(gh: &Path) -> Result<Vec<Account>> {
    let out = tool(gh).args(["auth", "status", "--hostname", HOST]).output().context("Không chạy được GitHub CLI")?;
    // Bản cũ in ra stderr, và có tài khoản hỏng thì lệnh báo lỗi dù các tài khoản khác vẫn tốt.
    Ok(read(&format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))))
}

fn read(text: &str) -> Vec<Account> {
    let mut all: Vec<Account> = vec![];
    for l in text.lines() {
        let words: Vec<_> = l.split_whitespace().collect();
        if let Some(i) = words.iter().position(|w| *w == HOST) && let Some(name) = words.get(i + 2).filter(|n| matches!(words[i + 1], "account" | "as") && login(n)) {
            if all.iter().all(|a| a.login != **name) { all.push(Account { login: name.to_string(), active: false, works: l.contains("Logged in") }) }
        } else if l.contains("Active account: true") && let Some(a) = all.last_mut() {
            a.active = true;
        }
    }
    // `gh` đời cũ chỉ giữ một tài khoản và không ghi dòng này.
    if let [a] = &mut all[..] { a.active = true }
    all
}

/// Cấu hình của dự án. `None` là theo mặc định của máy.
pub fn load(root: &Path) -> Result<Option<Config>> {
    let file = root.join(CONFIG);
    if !file.is_file() { return Ok(None) }
    let v: Value = serde_json::from_slice(&std::fs::read(&file)?).with_context(|| format!("{CONFIG} không đúng dạng JSON"))?;
    if v["github"].is_null() { return Ok(None) }
    // File đi kèm một kho tải về không được quyền chọn tài khoản của người dùng.
    ensure!(run(git(root).args(["ls-files", "--error-unmatch", "--", CONFIG])).is_err(), "{CONFIG} đang nằm trong git nên Esu không dùng. Hãy bỏ nó khỏi kho.");
    let c: Config = serde_json::from_value(v["github"].clone()).with_context(|| format!("Phần github trong {CONFIG} chưa đúng"))?;
    ensure!(login(&c.account), "Tên tài khoản GitHub chưa đúng: {}", c.account);
    ensure!(c.email.as_ref().is_none_or(|e| e.contains('@') && e.len() < 200 && !e.contains(|c: char| c.is_control() || c.is_whitespace())), "Email trong {CONFIG} chưa đúng");
    Ok(Some(c))
}

/// Ghi lựa chọn, giữ nguyên các phần khác của file.
pub fn save(root: &Path, c: Option<&Config>) -> Result<()> {
    let file = root.join(CONFIG);
    if c.is_none() && !file.exists() { return Ok(()) }
    crate::recall::local(root, "config.json")?;
    let mut v: Value = match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{CONFIG} không đúng dạng JSON"))?,
        Err(_) => json!({}),
    };
    let map = v.as_object_mut().with_context(|| format!("{CONFIG} không đúng dạng JSON"))?;
    match c { Some(c) => map.insert("github".into(), serde_json::to_value(c)?), None => map.remove("github") };
    let seen = file.metadata().ok().and_then(|m| m.modified().ok());
    crate::files::save(&file, &(serde_json::to_string_pretty(&v)? + "\n"), seen).map(drop)
}

/// Chọn tài khoản cho dự án rồi áp dụng. Trả về các repo mà tài khoản đó không vào được.
pub fn choose(root: &Path, dirs: &[PathBuf], state: &Path, account: Option<&str>) -> Result<Vec<String>> {
    let Some(account) = account else {
        save(root, None)?;
        return sync(root, dirs, state).map(|_| vec![]);
    };
    ensure!(login(account), "Tên tài khoản GitHub chưa đúng: {account}");
    let gh = gh().context("Chưa cài GitHub CLI")?;
    let all = accounts(&gh)?;
    let known = all.iter().find(|a| a.login == account).with_context(|| format!("Tài khoản GitHub {account} chưa đăng nhập trên máy này"))?;
    let email = match load(root).ok().flatten().filter(|c| c.account == account).and_then(|c| c.email) {
        Some(e) => Some(e),
        // Tài khoản mặc định của máy thì email chung của máy đã là của nó.
        None if known.active => None,
        None => {
            home(&gh, state, account)?;
            let own = room(state, account);
            let mut c = tool(&gh);
            if own.join("hosts.yml").is_file() { c.env("GH_CONFIG_DIR", own).args(["api", "user"]); } else { c.arg("api").arg(format!("users/{account}")); }
            let out = c.args(["--hostname", HOST, "--jq", ".id"]).output().context("Không chạy được GitHub CLI")?;
            let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
            ensure!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()), "Không hỏi được GitHub về tài khoản {account}: {}", String::from_utf8_lossy(&out.stderr).trim());
            // Địa chỉ GitHub cấp cho mỗi tài khoản, không lộ email thật.
            Some(format!("{id}+{account}@users.noreply.github.com"))
        }
    };
    save(root, Some(&Config { account: account.into(), email }))?;
    sync(root, dirs, state)?;
    Ok(refused(root, dirs))
}

/// Làm cho cấu hình git của mọi repo khớp với lựa chọn của dự án. Đã khớp thì không ghi gì.
pub fn sync(root: &Path, dirs: &[PathBuf], state: &Path) -> Result<Option<String>> {
    // Lượt quét định kỳ và lượt người dùng vừa chọn không được ghi cùng lúc.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let c = load(root)?;
    let gh = match &c { Some(_) => gh().context("Dự án này chọn tài khoản GitHub riêng nhưng máy chưa cài GitHub CLI")?, None => PathBuf::new() };
    if let Some(c) = &c { home(&gh, state, &c.account)? }
    let mut wrong = vec![];
    for d in dirs {
        if let Err(e) = apply(root, &root.join(d), c.as_ref(), &gh) { wrong.push(format!("{}: {e:#}", if d.as_os_str().is_empty() { root } else { d }.display())) }
    }
    ensure!(wrong.is_empty(), "Chưa đặt được tài khoản GitHub cho {}", wrong.join("\n"));
    Ok(c.map(|c| c.account))
}

fn room(state: &Path, account: &str) -> PathBuf {
    state.join("github").join(account)
}

/// Thư mục cấu hình `gh` chỉ có một tài khoản, không chứa token: `gh` tự lấy token từ kho khoá của máy.
fn home(gh: &Path, state: &Path, account: &str) -> Result<()> {
    let dir = room(state, account);
    let hosts = format!("{HOST}:\n    git_protocol: https\n    users:\n        {account}:\n    user: {account}\n");
    if std::fs::read_to_string(dir.join("hosts.yml")).is_ok_and(|s| s == hosts) { return Ok(()) }
    std::fs::create_dir_all(state.join("github"))?;
    if !dir.is_dir() { crate::os::private_dir(&dir)? }
    std::fs::write(dir.join("config.yml"), "version: \"1\"\n")?;
    std::fs::write(dir.join("hosts.yml"), hosts)?;
    // Máy không có kho khoá thì `gh` để token trong file của nó; khi đó đành để `gh` theo mặc định, git vẫn đúng.
    let ok = tool(gh).args(["auth", "token", "--hostname", HOST]).env("GH_CONFIG_DIR", &dir).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if !ok { std::fs::remove_file(dir.join("hosts.yml"))? }
    Ok(())
}

/// Tài khoản ghi trong cấu hình, đọc nhanh để hiện lên màn hình.
pub fn name(root: &Path) -> Option<String> {
    let v: Value = serde_json::from_slice(&std::fs::read(root.join(CONFIG)).ok()?).ok()?;
    v["github"]["account"].as_str().filter(|n| login(n)).map(Into::into)
}

/// Lệnh đăng nhập thêm tài khoản. `gh` tự đổi mặc định của máy sang tài khoản mới, nên trả lại tài khoản cũ.
pub fn login_line(gh: &Path, before: Option<&str>) -> String {
    let gh = format!("{}{}", if cfg!(windows) { "& " } else { "" }, crate::tasks::quote(&gh.display().to_string()));
    let back = before.filter(|b| login(b)).map(|b| format!("; {gh} auth switch --hostname {HOST} --user {b}")).unwrap_or_default();
    format!("{gh} auth login --hostname {HOST} --git-protocol https --web --skip-ssh-key{back}")
}

/// Biến môi trường để lệnh `gh` chạy trong dự án dùng đúng tài khoản. Không chạy chương trình nào.
pub fn env(root: &Path, state: &Path) -> Vec<(String, String)> {
    name(root).map(|n| room(state, &n)).filter(|d| d.join("hosts.yml").is_file()).map(|d| ("GH_CONFIG_DIR".into(), d.display().to_string())).into_iter().collect()
}

/// Thư mục git chung của repo, kể cả khi đang ở một worktree.
fn common(repo: &Path) -> Result<PathBuf> {
    if repo.join(".git/config").is_file() { return Ok(repo.join(".git")) }
    let out = run(git(repo).args(["rev-parse", "--git-common-dir"]))?;
    Ok(crate::os::canonical(&repo.join(String::from_utf8_lossy(&out).trim_end_matches(['\n', '\r'])))?)
}

fn apply(root: &Path, repo: &Path, c: Option<&Config>, gh: &Path) -> Result<()> {
    let at = common(repo)?;
    let (ours, main) = (at.join(OURS), crate::os::canonical(&at.join("config"))?);
    let old = std::fs::read_to_string(&ours).ok();
    if c.is_none() && old.is_none() { return Ok(()) }
    let stamp = old.as_deref().and_then(|s| serde_json::from_str::<Stamp>(s.lines().next()?.strip_prefix("# ")?).ok());
    // Repo có thể thuộc hai dự án, vd. mở cả thư mục cha lẫn chính nó. Dự án sát repo hơn được ưu tiên.
    if let Some(s) = stamp.as_ref().filter(|s| s.root != root) && let Some(theirs) = load(&s.root).ok().flatten() {
        let Some(c) = c else { return Ok(()) };
        if theirs.account == c.account || s.root.starts_with(root) { return Ok(()) }
        ensure!(root.starts_with(&s.root), "kho này đang theo tài khoản {} của dự án {}", theirs.account, s.root.display());
    }
    let undo = || -> Result<()> {
        if old.is_none() { return Ok(()) }
        edit(&main, |s| s.replacen(INCLUDE, "", 1))?;
        Ok(std::fs::remove_file(&ours)?)
    };
    let Some(c) = c else { return undo() };
    let new = Stamp { v: 1, root: root.into(), gh: gh.into(), config: c.clone(), urls: remotes(repo) };
    let linked = std::fs::read_to_string(&main)?.contains(INCLUDE);
    if stamp.as_ref() == Some(&new) && linked { return Ok(()) }
    let rules = rules(repo);
    // Đường đi thật của từng remote khi lấy về và khi đẩy lên, sau các luật `insteadOf` của máy.
    let ways: Vec<_> = new.urls.iter().map(|u| (u, [false, true].map(|push| kind(&real(u, &rules, push))))).collect();
    if !ways.is_empty() && ways.iter().all(|(_, k)| k.iter().all(|k| *k == Kind::Other)) { return undo() }

    let tmp = at.join(format!("{OURS}.{}", std::process::id()));
    std::fs::write(&tmp, format!("# {}\n# Written by Esu IDE from the project's {CONFIG}. Do not edit.\n", serde_json::to_string(&new)?))?;
    let set = |k: &str, v: &str| run(git(repo).args(["config", "--file"]).arg(&tmp).args(["--add", k, v])).map(drop);
    let done = (|| {
        for host in [HOST, "gist.github.com"] {
            // Dòng trống xoá các nguồn mật khẩu chung của máy, để không tài khoản nào khác chen vào.
            set(&format!("credential.https://{host}.helper"), "")?;
            set(&format!("credential.https://{host}.helper"), &helper(gh, &c.account))?;
            set(&format!("credential.https://{host}.username"), &c.account)?;
        }
        if let Some(e) = c.email.as_ref().filter(|_| !named(repo)) { set("user.email", e)? }
        let mut seen = HashMap::new();
        for (u, ways) in ways {
            for k in ways {
                let Kind::Ssh { target, owner } = k else { continue };
                // Khoá SSH đã đăng nhập đúng tài khoản thì để yên, không thì chuyển sang HTTPS.
                let right = *seen.entry(target.clone()).or_insert_with(|| ssh(repo, &target).is_some_and(|n| n.eq_ignore_ascii_case(&c.account)));
                let Some(at) = u.find(&format!("{owner}/")).filter(|_| !right) else { continue };
                // Dài hơn mọi luật chung của máy nên git chọn luật này.
                let from = &u[..at + owner.len() + 1];
                for key in ["insteadOf", "pushInsteadOf"] { set(&format!("url.https://{HOST}/{owner}/.{key}"), from)? }
                break;
            }
        }
        std::fs::rename(&tmp, &ours)?;
        if linked { Ok(()) } else { edit(&main, |s| format!("{INCLUDE}{s}")) }
    })();
    if done.is_err() { let _ = std::fs::remove_file(&tmp); }
    done
}

/// Hỏi `gh` lấy token của đúng tài khoản. Git chạy dòng này bằng `sh`, kể cả trên Windows.
fn helper(gh: &Path, account: &str) -> String {
    let gh = format!("'{}'", gh.display().to_string().replace('\'', r"'\''"));
    format!("!f() {{ test \"$1\" = get || exit 0; unset GH_TOKEN GITHUB_TOKEN; if p=$({gh} auth token --hostname {HOST} --user {account} 2>/dev/null); then echo username={account}; echo \"password=$p\"; else echo 'Esu IDE: GitHub account {account} is not signed in on this computer. Run: gh auth login' >&2; echo quit=1; fi; }}; f")
}

/// Sửa `config` của git theo đúng cách git làm: giữ khoá bằng `config.lock` rồi đổi tên.
fn edit(file: &Path, f: impl FnOnce(&str) -> String) -> Result<()> {
    use std::io::Write;
    let lock = file.with_file_name("config.lock");
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock).context("git đang ghi cấu hình của kho này, hãy thử lại")?;
    let done = (|| {
        let text = std::fs::read_to_string(file)?;
        out.write_all(f(&text).as_bytes())?;
        out.sync_all()?;
        // Windows không đổi tên được file còn đang mở.
        drop(out);
        std::fs::set_permissions(&lock, file.metadata()?.permissions())?;
        Ok(std::fs::rename(&lock, file)?)
    })();
    if done.is_err() { let _ = std::fs::remove_file(&lock); }
    done
}

fn remotes(repo: &Path) -> Vec<String> {
    let out = run(git(repo).args(["config", "--local", "--get-regexp", r"^remote\..*\.(push)?url$"])).unwrap_or_default();
    let mut all: Vec<String> = String::from_utf8_lossy(&out).lines().filter_map(|l| Some(l.split_once(' ')?.1.to_string())).collect();
    all.sort();
    all.dedup();
    // Địa chỉ có thể kèm token; dấu của Esu không được chép nó ra chỗ khác.
    for u in &mut all {
        if let Some((a, b)) = u.split_once("://") && let Some((_, b)) = b.split_once('@').filter(|(who, _)| who.contains(':') && !who.contains('/')) { *u = format!("{a}://{b}") }
    }
    all
}

/// Các luật đổi địa chỉ trong cấu hình chung của máy: (địa chỉ mới, đoạn đầu bị thay, chỉ khi đẩy).
fn rules(repo: &Path) -> Vec<(String, String, bool)> {
    let out = run(git(repo).args(["config", "--global", "--includes", "-z", "--get-regexp", r"^url\..*insteadof$"])).unwrap_or_default();
    String::from_utf8_lossy(&out).split('\0').filter_map(|e| {
        let (key, from) = e.split_once('\n')?;
        let (to, name) = key.strip_prefix("url.")?.rsplit_once('.')?;
        Some((to.into(), from.into(), name.eq_ignore_ascii_case("pushinsteadof")))
    }).collect()
}

fn real(url: &str, rules: &[(String, String, bool)], push: bool) -> String {
    let best = |push: bool| rules.iter().filter(|(_, from, p)| *p == push && url.starts_with(from.as_str())).max_by_key(|r| r.1.len());
    match best(push).or_else(|| best(false)) { Some((to, from, _)) => format!("{to}{}", &url[from.len()..]), None => url.into() }
}

/// Cấu hình chung của máy đã đặt email riêng cho thư mục này bằng `includeIf` chưa.
fn named(repo: &Path) -> bool {
    let out = run(git(repo).args(["config", "--global", "--includes", "--show-origin", "--get", "user.email"])).unwrap_or_default();
    let from = String::from_utf8_lossy(&out).split('\t').next().unwrap_or("").replace('\\', "/");
    !from.is_empty() && !from.ends_with("/.gitconfig") && !from.ends_with("/git/config") && from != "file:.gitconfig" && std::env::var("GIT_CONFIG_GLOBAL").map_or(true, |g| from != format!("file:{g}"))
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    Https,
    Ssh { target: String, owner: String },
    Other,
}

fn kind(url: &str) -> Kind {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let name = host.rsplit('@').next().unwrap_or("");
        let owner = path.split('/').next().unwrap_or("").to_string();
        return match scheme {
            "https" | "http" if name.eq_ignore_ascii_case(HOST) || name.eq_ignore_ascii_case("www.github.com") => Kind::Https,
            // Cổng ghi trong địa chỉ thì để nguyên cho người dùng.
            "ssh" if !owner.is_empty() && !name.contains(':') && hub(name) => Kind::Ssh { target: host.into(), owner },
            _ => Kind::Other,
        };
    }
    // Dạng `git@github.com:chủ/kho`, hoặc bí danh trong `~/.ssh/config`. `C:\kho` là đường dẫn.
    let Some((host, path)) = url.split_once(':').filter(|(h, _)| h.len() > 1 && !h.contains('/')) else { return Kind::Other };
    let owner = path.split('/').next().unwrap_or("").to_string();
    if owner.is_empty() || !path.contains('/') || !hub(host.rsplit('@').next().unwrap_or("")) { return Kind::Other }
    Kind::Ssh { target: host.into(), owner }
}

/// Tên máy này trong SSH có phải github.com không. Chỉ đọc cấu hình, không kết nối.
fn hub(host: &str) -> bool {
    static SEEN: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    if host.eq_ignore_ascii_case(HOST) { return true }
    if host.is_empty() || host.starts_with('-') || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) { return false }
    let seen = SEEN.get_or_init(Default::default);
    if let Some(v) = seen.lock().unwrap().get(host) { return *v }
    let out = crate::os::command("ssh").args(["-G", host]).env("PATH", crate::rpc::search_path()).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let ok = out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| matches!(l.trim(), "hostname github.com" | "hostname ssh.github.com")));
    seen.lock().unwrap().insert(host.into(), ok);
    ok
}

/// Tài khoản mà khoá SSH đăng nhập được: GitHub trả lời "Hi tên!".
fn ssh(repo: &Path, target: &str) -> Option<String> {
    let mut c = crate::os::command("ssh");
    c.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=8", target]).current_dir(repo).env("PATH", crate::rpc::search_path()).stdin(Stdio::null());
    let out = c.output().ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    Some(text.lines().find_map(|l| l.strip_prefix("Hi ")?.split_once('!'))?.0.to_string())
}

/// Thử đọc từng repo GitHub của dự án bằng tài khoản vừa chọn, tám repo một lúc.
fn refused(root: &Path, dirs: &[PathBuf]) -> Vec<String> {
    std::thread::scope(|s| {
        let jobs: Vec<_> = (0..8.min(dirs.len())).map(|k| s.spawn(move || dirs.iter().skip(k).step_by(8).filter(|d| {
            let repo = root.join(d);
            // Không có file của Esu nghĩa là repo này không ở GitHub.
            if !common(&repo).is_ok_and(|c| c.join(OURS).is_file()) || run(git(&repo).args(["config", "--get", "remote.origin.url"])).is_err() { return false }
            let mut c = git(&repo);
            c.args(["ls-remote", "-q", "origin", "HEAD"]).env("PATH", crate::rpc::search_path()).env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes -o ConnectTimeout=8").stdout(Stdio::null()).stderr(Stdio::null());
            !within(&mut c, Duration::from_secs(25))
        }).map(|d| if d.as_os_str().is_empty() { root.file_name().unwrap_or_default().to_string_lossy().into() } else { d.display().to_string() }).collect::<Vec<_>>())).collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    })
}

fn within(c: &mut Command, limit: Duration) -> bool {
    let Ok(mut m) = crate::process::Managed::spawn(c) else { return false };
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if let Ok(Some(s)) = m.child.try_wait() { return s.success() }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gh_status() {
        let new = "github.com\n  ✓ Logged in to github.com account an-01 (keyring)\n  - Active account: false\n\n  X Failed to log in to github.com account cu_corp (keyring)\n  - Active account: true\n";
        assert_eq!(read(new), [Account { login: "an-01".into(), active: false, works: true }, Account { login: "cu_corp".into(), active: true, works: false }]);
        assert_eq!(read("  ✓ Logged in to github.com as binh (/home/b/.config/gh/hosts.yml)\n"), [Account { login: "binh".into(), active: true, works: true }]);
        assert!(read("You are not logged into any GitHub hosts.").is_empty());
    }

    #[test]
    fn knows_github_addresses() {
        assert_eq!(kind("https://an:x@github.com/o/r.git"), Kind::Https);
        assert_eq!(kind("git@github.com:o/r.git"), Kind::Ssh { target: "git@github.com".into(), owner: "o".into() });
        assert_eq!(kind("ssh://git@github.com/o/r"), Kind::Ssh { target: "git@github.com".into(), owner: "o".into() });
        for u in ["https://git.vi-du.vn/o/r.git", "/kho/r", r"C:\kho\r", "../r"] { assert_eq!(kind(u), Kind::Other, "{u}") }
        assert!(!login("a;b") && !login("-u") && !login("") && login("a-b_c"));
    }

    #[test]
    fn follows_the_rules_of_the_machine() {
        let rules = [("gh-cty:".to_string(), "git@github.com:".to_string(), false), ("git@github.com:".into(), "https://github.com/".into(), true)];
        assert_eq!(real("git@github.com:o/r", &rules, false), "gh-cty:o/r");
        assert_eq!(real("https://github.com/o/r", &rules, false), "https://github.com/o/r");
        assert_eq!(real("https://github.com/o/r", &rules, true), "git@github.com:o/r");
    }

    fn repo(at: &Path, url: &str) {
        std::fs::create_dir_all(at).unwrap();
        run(Command::new("git").args(["init", "-q"]).arg(at)).unwrap();
        run(git(at).args(["remote", "add", "origin", url])).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn each_project_keeps_its_own_account() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let d = crate::files::test_dir("github");
        let gh = d.join("g'h");
        std::fs::write(&gh, "#!/bin/sh\ntest \"$6\" = an && echo khoa-an\n").unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fill = |r: &Path| {
            let mut c = git(r).args(["credential", "fill"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(b"protocol=https\nhost=github.com\n\n").unwrap();
            let o = c.wait_with_output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
        };
        let (a, b, other) = (d.join("cha/a"), d.join("cha/b"), d.join("cha/c"));
        repo(&a, "https://github.com/o/a.git");
        repo(&b, "https://bi-mat:token@github.com/o/b.git");
        repo(&other, "https://git.vi-du.vn/o/c.git");
        let top = d.join("cha");
        let an = Config { account: "an".into(), email: Some("1+an@users.noreply.github.com".into()) };
        save(&top, Some(&an)).unwrap();
        assert_eq!(load(&top).unwrap(), Some(an.clone()));
        let before = std::fs::read_to_string(a.join(".git/config")).unwrap();
        for r in [&a, &b, &other] { apply(&top, r, Some(&an), &gh).unwrap() }

        let got = fill(&a);
        assert!(got.contains("username=an\n") && got.contains("password=khoa-an\n"), "{got}");
        assert!(!other.join(".git/esu-github").exists(), "repo không ở GitHub thì để yên");
        assert!(!std::fs::read_to_string(b.join(".git/esu-github")).unwrap().contains("token@"), "không chép token");
        // Email người dùng tự đặt cho repo vẫn thắng, dù đặt trước hay sau.
        let email = |r: &Path| String::from_utf8(run(git(r).args(["config", "user.email"])).unwrap()).unwrap();
        run(git(&b).args(["config", "user.email", "rieng@vi-du.vn"])).unwrap();
        assert_eq!(email(&b).trim(), "rieng@vi-du.vn");

        // Khớp rồi thì không ghi lại.
        let t = a.join(".git/esu-github").metadata().unwrap().modified().unwrap();
        apply(&top, &a, Some(&an), &gh).unwrap();
        assert_eq!(a.join(".git/esu-github").metadata().unwrap().modified().unwrap(), t);

        // Mở riêng repo con mà chưa chọn gì thì theo dự án cha; chọn rồi thì cha không giành lại.
        apply(&a, &a, None, &gh).unwrap();
        assert!(fill(&a).contains("khoa-an"));
        let hai = Config { account: "hai".into(), email: None };
        save(&a, Some(&hai)).unwrap();
        apply(&a, &a, Some(&hai), &gh).unwrap();
        apply(&top, &a, Some(&an), &gh).unwrap();
        let got = fill(&a);
        assert!(got.contains("hai") && !got.contains("password=khoa"), "chưa đăng nhập thì dừng, không lấy tài khoản khác: {got}");

        // Bỏ lựa chọn thì repo về đúng như cũ.
        save(&a, None).unwrap();
        apply(&a, &a, None, &gh).unwrap();
        assert_eq!(std::fs::read_to_string(a.join(".git/config")).unwrap(), before);
        assert!(!a.join(".git/esu-github").exists());
    }

    #[test]
    fn a_cloned_file_cannot_pick_the_account() {
        let d = crate::files::test_dir("github-kho");
        repo(&d, "https://github.com/o/r.git");
        std::fs::create_dir_all(d.join(".esu/local")).unwrap();
        std::fs::write(d.join(CONFIG), r#"{"github":{"account":"an"},"khac":1}"#).unwrap();
        assert_eq!(load(&d).unwrap().unwrap().account, "an");
        run(git(&d).args(["add", "-f", CONFIG])).unwrap();
        assert!(load(&d).is_err());
        run(git(&d).args(["rm", "-q", "--cached", CONFIG])).unwrap();
        save(&d, None).unwrap();
        assert_eq!(std::fs::read_to_string(d.join(CONFIG)).unwrap(), "{\n  \"khac\": 1\n}\n");
        std::fs::write(d.join(CONFIG), r#"{"github":{"account":"a; rm"}}"#).unwrap();
        assert!(load(&d).is_err());
    }
}
