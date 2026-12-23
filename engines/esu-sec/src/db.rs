//! Cơ sở dữ liệu cục bộ dựng từ kho công khai của OSV. Chỉ tải dữ liệu lỗ hổng
//! về; không gửi tên thư viện của dự án đi đâu.
use crate::intel::{self, Notice, Via};
use crate::osv::{Level, Range, Record};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::sync::Mutex;

const BASE: &str = "https://osv-vulnerabilities.storage.googleapis.com";
// CISA chặn tải tự động ở cisa.gov; đây là kho chính thức của họ trên GitHub.
const KEV_URL: &str = "https://raw.githubusercontent.com/cisagov/kev-data/main/known_exploited_vulnerabilities.json";
const EPSS_URL: &str = "https://epss.empiricalsecurity.com/epss_scores-current.csv.gz";
const CVE_API: &str = "https://api.github.com/repos/CVEProject/cvelistV5/releases";
const CVE_DL: &str = "https://github.com/CVEProject/cvelistV5/releases/download";
pub const ECOSYSTEMS: [&str; 6] = ["Go", "npm", "crates.io", "PyPI", "Packagist", "Pub"];
/// Ít hơn mức này thì tải từng bản ghi, nhiều hơn thì tải lại cả gói.
const INCREMENTAL_MAX: usize = 400;
/// Đổi khi cấu trúc bảng đổi; DB cũ sẽ được dựng lại.
const SCHEMA: i64 = 2;
/// Tên các nguồn bổ sung, dùng chung bảng `source` với các hệ sinh thái.
pub const KEV: &str = "KEV";
pub const EPSS: &str = "EPSS";
pub const CVELIST: &str = "CVEList";
pub const INTEL: [&str; 3] = [KEV, EPSS, CVELIST];
/// Tuỳ chọn: chỉ dùng khi người dùng có token Cloudflare của riêng họ.
pub const ZEROWIRE: &str = "ZeroWire";
const ZEROWIRE_URL: &str = "https://api.cloudflare.com/client/v4/radar/zero_wire/briefings";
/// Cảnh báo sớm chỉ giữ CVE công bố trong khoảng này: lâu hơn thì OSV đã kịp có.
const EARLY_DAYS: i64 = 30;

pub struct Db {
    conn: Connection,
}

pub struct Vuln {
    pub id: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub level: Level,
    pub score: Option<f32>,
    pub ranges: Vec<Range>,
    pub versions: Vec<String>,
}

/// Có trong danh mục KEV: đã có kẻ khai thác ngoài thực tế.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Exploited {
    pub added: String,
    pub ransomware: bool,
}

/// Bản phân tích Zero Wire của Cloudforce One.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all(deserialize = "camelCase"))]
pub struct Briefing {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub risk: String,
    pub recommended_action: String,
    #[serde(default)]
    pub main_action: Option<String>,
    pub date_modified: String,
    #[serde(default, skip_serializing)]
    pub cves: Vec<String>,
}

#[derive(serde::Deserialize)]
struct BriefingPage {
    result: BriefingList,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BriefingList {
    briefings: Vec<Briefing>,
    total_count: usize,
}

#[derive(Debug, serde::Serialize)]
pub struct Updated {
    pub ecosystem: String,
    /// `none`, `incremental` hoặc `full`.
    pub mode: &'static str,
    pub records: usize,
}

pub fn normalize(eco: &str, name: &str) -> String {
    match eco {
        "PyPI" => {
            let mut out = String::new();
            for c in name.to_lowercase().chars() {
                let c = if matches!(c, '_' | '.') { '-' } else { c };
                if !(c == '-' && out.ends_with('-')) {
                    out.push(c);
                }
            }
            out
        }
        "Packagist" => name.to_lowercase(),
        _ => name.into(),
    }
}

/// Bỏ `Z` để so theo thứ tự chữ đúng cả khi số chữ số lẻ khác nhau.
fn stamp(s: &str) -> &str {
    s.trim_end_matches('Z')
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        Self::init(Connection::open(path)?)
    }

    /// Mở chỉ để đọc: quét được cả khi tiến trình khác đang cập nhật.
    pub fn open_read(path: &Path) -> Result<Self> {
        if !path.exists() {
            bail!("Chưa có dữ liệu CVE, hãy chạy esu-sec update");
        }
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if v != SCHEMA {
            bail!("Dữ liệu CVE thuộc phiên bản engine khác, hãy chạy esu-sec update");
        }
        Ok(Self { conn })
    }

    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "cache_size", -8000)?;
        let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        // Bản 1 chỉ thiếu bảng mới, giữ lại được dữ liệu OSV.
        if !(0..=SCHEMA).contains(&v) {
            conn.execute_batch("DROP TABLE IF EXISTS vuln; DROP TABLE IF EXISTS affected; DROP TABLE IF EXISTS source;
                 DROP TABLE IF EXISTS kev; DROP TABLE IF EXISTS epss; DROP TABLE IF EXISTS notice; DROP TABLE IF EXISTS target; DROP TABLE IF EXISTS briefing;")?;
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS vuln(id TEXT PRIMARY KEY, aliases TEXT, summary TEXT, level TEXT, score REAL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS affected(eco TEXT, name TEXT, id TEXT, ranges TEXT, versions TEXT);
             CREATE INDEX IF NOT EXISTS by_name ON affected(eco, name);
             CREATE INDEX IF NOT EXISTS by_id ON affected(id, eco);
             CREATE TABLE IF NOT EXISTS source(eco TEXT PRIMARY KEY, modified TEXT, checked INTEGER);
             CREATE TABLE IF NOT EXISTS kev(cve TEXT PRIMARY KEY, added TEXT, ransomware INTEGER) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS epss(cve TEXT PRIMARY KEY, score REAL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS notice(cve TEXT PRIMARY KEY, title TEXT, published TEXT, level TEXT, score REAL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS target(eco TEXT, name TEXT, cve TEXT, via TEXT, ranges TEXT, versions TEXT);
             CREATE TABLE IF NOT EXISTS briefing(cve TEXT, body TEXT);
             CREATE INDEX IF NOT EXISTS briefing_cve ON briefing(cve);
             CREATE INDEX IF NOT EXISTS target_name ON target(eco, name);
             CREATE INDEX IF NOT EXISTS target_cve ON target(cve);",
        )?;
        conn.pragma_update(None, "user_version", SCHEMA)?;
        Ok(Self { conn })
    }

    /// (hệ sinh thái, lúc kiểm tra gần nhất tính bằng giây Unix).
    pub fn sources(&self) -> Result<Vec<(String, i64)>> {
        let mut q = self.conn.prepare("SELECT eco, checked FROM source ORDER BY eco")?;
        let r = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(r.collect::<Result<_, _>>()?)
    }

    pub fn lookup(&self, eco: &str, name: &str) -> Result<Vec<Vuln>> {
        let mut q = self.conn.prepare_cached(
            "SELECT v.id, v.aliases, v.summary, v.level, v.score, a.ranges, a.versions
             FROM affected a JOIN vuln v ON v.id = a.id WHERE a.eco = ?1 AND a.name = ?2",
        )?;
        let mut rows = q.query(params![eco, normalize(eco, name)])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let js = |i| r.get::<_, String>(i);
            out.push(Vuln {
                id: r.get(0)?,
                aliases: serde_json::from_str(&js(1)?)?,
                summary: r.get(2)?,
                level: serde_json::from_str(&js(3)?)?,
                score: r.get(4)?,
                ranges: serde_json::from_str(&js(5)?)?,
                versions: serde_json::from_str(&js(6)?)?,
            });
        }
        Ok(out)
    }

    /// (có trong danh mục KEV thì kèm ngày và có dùng cho mã độc tống tiền không, điểm EPSS cao nhất).
    pub fn threat<'a>(&self, ids: impl Iterator<Item = &'a String>) -> Result<(Option<Exploited>, Option<f32>)> {
        let (mut kev, mut epss) = (None, None::<f32>);
        for id in ids.filter(|i| i.starts_with("CVE-")) {
            let k = self.conn.prepare_cached("SELECT added, ransomware FROM kev WHERE cve=?1")?
                .query_row([id], |r| Ok(Exploited { added: r.get(0)?, ransomware: r.get(1)? })).optional()?;
            kev = kev.or(k);
            let e: Option<f32> = self.conn.prepare_cached("SELECT score FROM epss WHERE cve=?1")?
                .query_row([id], |r| r.get(0)).optional()?;
            epss = epss.into_iter().chain(e).reduce(f32::max);
        }
        Ok((kev, epss))
    }

    /// Các CVE mới trong CVE List có nhắc tới gói này, chưa xét phiên bản.
    pub fn notices(&self, eco: &str, name: &str) -> Result<Vec<(Vuln, Via, String)>> {
        let name = normalize(eco, name);
        let mut q = self.conn.prepare_cached(
            "SELECT n.cve, n.title, n.level, n.score, t.ranges, t.versions, t.via, n.published, t.eco, t.name
             FROM target t JOIN notice n ON n.cve = t.cve
             WHERE (t.eco = ?1 AND t.name = ?2) OR (t.eco = ?3 AND t.name = ?4)
                OR (?1 = 'Go' AND t.eco = 'Go' AND t.name > ?2 || '/' AND t.name < ?2 || '0')",
        )?;
        // Go nhận diện bằng kho; các hệ khác chỉ còn cách so tên.
        let (kind, key) = if eco == "Go" {
            (intel::BY_REPO, intel::repo_of(&name).unwrap_or_default())
        } else {
            (intel::BY_NAME, name.to_lowercase())
        };
        let mut rows = q.query(params![eco, name, kind, key])?;
        let mut out: Vec<(Vuln, Via, String)> = vec![];
        while let Some(r) = rows.next()? {
            // `mô-đun/v2` là mô-đun khác, không phải gói con.
            let (teco, tname): (String, String) = (r.get(8)?, r.get(9)?);
            let sub = tname.strip_prefix(&name).and_then(|s| s.strip_prefix("/v"));
            if teco == "Go" && sub.is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit())) {
                continue;
            }
            let js = |i| r.get::<_, String>(i);
            let v = Vuln {
                id: r.get(0)?,
                aliases: vec![],
                summary: r.get(1)?,
                level: serde_json::from_str(&js(2)?)?,
                score: r.get(3)?,
                ranges: serde_json::from_str(&js(4)?)?,
                versions: serde_json::from_str(&js(5)?)?,
            };
            out.push((v, serde_json::from_str(&js(6)?)?, r.get(7)?));
        }
        Ok(out)
    }

    fn put_notice(tx: &Transaction, id: &str, n: Option<&Notice>, oldest: &str) -> Result<()> {
        tx.prepare_cached("DELETE FROM target WHERE cve=?1")?.execute([id])?;
        tx.prepare_cached("DELETE FROM notice WHERE cve=?1")?.execute([id])?;
        let Some(n) = n.filter(|n| !n.targets.is_empty() && n.published.as_str() >= oldest) else { return Ok(()) };
        tx.prepare_cached("INSERT INTO notice VALUES(?1,?2,?3,?4,?5)")?
            .execute(params![id, n.title, n.published, serde_json::to_string(&n.level)?, n.score])?;
        for t in &n.targets {
            tx.prepare_cached("INSERT INTO target VALUES(?1,?2,?3,?4,?5,?6)")?.execute(params![
                t.eco, t.name, id, serde_json::to_string(&t.via)?, serde_json::to_string(&t.ranges)?, serde_json::to_string(&t.versions)?
            ])?;
        }
        Ok(())
    }

    pub fn briefing<'a>(&self, ids: impl Iterator<Item = &'a String>) -> Result<Option<Briefing>> {
        for id in ids.filter(|i| i.starts_with("CVE-")) {
            let b: Option<String> = self.conn.prepare_cached("SELECT body FROM briefing WHERE cve=?1")?
                .query_row([id], |r| r.get(0)).optional()?;
            if let Some(b) = b {
                return Ok(Some(serde_json::from_str(&b)?));
            }
        }
        Ok(None)
    }

    fn put_briefings(&mut self, all: &[Briefing]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM briefing", [])?;
        for b in all {
            // Đọc lại bằng tên trường của API, nên lưu đúng dạng đó.
            let body = serde_json::json!({"slug": b.slug, "title": b.title, "summary": b.summary, "risk": b.risk,
                "recommendedAction": b.recommended_action, "mainAction": b.main_action, "dateModified": b.date_modified});
            for c in &b.cves {
                tx.execute("INSERT INTO briefing VALUES(?1,?2)", params![c.to_uppercase(), body.to_string()])?;
            }
        }
        Ok(tx.commit()?)
    }

    /// Token chỉ dùng cho lần gọi này, không ghi xuống đĩa.
    pub fn update_briefings(&mut self, token: &str, now: i64) -> Result<Updated> {
        let mut all: Vec<Briefing> = vec![];
        loop {
            let url = format!("{ZEROWIRE_URL}?limit=100&offset={}", all.len());
            // Lỗi của ureq không chứa header nên token không lọt vào thông báo.
            let body = ureq::get(&url).header("Authorization", &format!("Bearer {token}")).call()
                .context("Không lấy được bản phân tích Zero Wire (token cần quyền Radar Read)")?.into_body().into_reader();
            let page: BriefingPage = serde_json::from_reader(BufReader::new(body))?;
            let done = page.result.briefings.is_empty() || all.len() + page.result.briefings.len() >= page.result.total_count;
            all.extend(page.result.briefings);
            if done {
                break;
            }
        }
        self.put_briefings(&all)?;
        self.conn.execute("INSERT OR REPLACE INTO source VALUES(?1,'',?2)", params![ZEROWIRE, now])?;
        Ok(Updated { ecosystem: ZEROWIRE.into(), mode: "full", records: all.len() })
    }

    fn since(&self, source: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT modified FROM source WHERE eco=?1", [source], |r| r.get(0)).optional()?)
    }

    /// Cập nhật một nguồn bổ sung. Tải xong mới mở giao dịch ghi.
    pub fn update_intel(&mut self, source: &str, now: i64) -> Result<Updated> {
        let since = self.since(source)?;
        let (stamp, mode, records) = match source {
            KEV => self.kev(since.as_deref())?,
            EPSS => self.epss(since.as_deref())?,
            CVELIST => self.cvelist(since.as_deref(), now)?,
            _ => bail!("Không có nguồn {source}"),
        };
        self.conn.execute("INSERT OR REPLACE INTO source VALUES(?1,?2,?3)", params![source, stamp, now])?;
        Ok(Updated { ecosystem: source.into(), mode, records })
    }

    fn kev(&mut self, since: Option<&str>) -> Result<(String, &'static str, usize)> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Catalog {
            date_released: String,
            vulnerabilities: Vec<Entry>,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Entry {
            #[serde(rename = "cveID")]
            cve: String,
            date_added: String,
            #[serde(default)]
            known_ransomware_campaign_use: String,
        }
        let c: Catalog = serde_json::from_reader(BufReader::new(get(KEV_URL)?))?;
        if c.vulnerabilities.is_empty() {
            bail!("Danh mục KEV trống");
        }
        if since == Some(&c.date_released) {
            return Ok((c.date_released, "none", 0));
        }
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM kev", [])?;
        for e in &c.vulnerabilities {
            tx.prepare_cached("INSERT OR REPLACE INTO kev VALUES(?1,?2,?3)")?
                .execute(params![e.cve, e.date_added, e.known_ransomware_campaign_use == "Known"])?;
        }
        tx.commit()?;
        Ok((c.date_released, "full", c.vulnerabilities.len()))
    }

    fn epss(&mut self, since: Option<&str>) -> Result<(String, &'static str, usize)> {
        let mut lines = BufReader::new(flate2::read::GzDecoder::new(get(EPSS_URL)?)).lines();
        // Dòng đầu: #model_version:…,score_date:…
        let head = lines.next().context("Tệp EPSS trống")??;
        let date = head.split("score_date:").nth(1).context("Tệp EPSS không có ngày")?.to_string();
        if since == Some(&date) {
            return Ok((date, "none", 0));
        }
        let rows = lines.skip(1).collect::<Result<Vec<_>, _>>()?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM epss", [])?;
        let mut n = 0;
        for l in &rows {
            let mut c = l.split(',');
            let (Some(cve), Some(Ok(score))) = (c.next(), c.next().map(str::parse::<f64>)) else { continue };
            tx.prepare_cached("INSERT OR REPLACE INTO epss VALUES(?1,?2)")?.execute(params![cve, score])?;
            n += 1;
        }
        if n == 0 {
            bail!("Tệp EPSS không có điểm nào");
        }
        tx.commit()?;
        Ok((date, "full", n))
    }

    fn cvelist(&mut self, since: Option<&str>, now: i64) -> Result<(String, &'static str, usize)> {
        // Mỗi giờ có một bản phát hành chứa mọi thay đổi từ đầu ngày; cuối ngày có bản trọn ngày.
        let latest: serde_json::Value = serde_json::from_reader(get(&format!("{CVE_API}/latest"))?)?;
        let tag = latest["tag_name"].as_str().context("CVE List không có bản phát hành")?.to_string();
        if since == Some(&tag) {
            return Ok((tag, "none", 0));
        }
        let today = now.div_euclid(86400);
        let last = tag.get(4..14).and_then(day).context("Không hiểu tên bản phát hành CVE List")?;
        let from = since.and_then(|t| day(t.get(4..14)?)).unwrap_or(0).max(today - EARLY_DAYS);
        // Bản cuối cùng là `latest`; các ngày trước đó lấy bản trọn ngày.
        let mut jobs: Vec<String> = (from..last)
            .map(|d| {
                let d = date(d);
                format!("{CVE_DL}/cve_{d}_at_end_of_day/{d}_delta_CVEs_at_end_of_day.zip")
            })
            .collect();
        let delta = latest["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str().is_some_and(|n| n.contains("_delta_CVEs_")));
        jobs.push(delta.and_then(|a| a["browser_download_url"].as_str()).context("Bản phát hành CVE List thiếu tệp thay đổi")?.into());
        let mut days = parallel(&jobs, 4, |url| notices(url))?;
        // Ngày sau đè ngày trước.
        days.sort_by_key(|(i, _)| *i);
        let oldest = date(today - EARLY_DAYS);
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for (id, notice) in days.iter().flat_map(|d| &d.1) {
            Self::put_notice(&tx, id, notice.as_ref(), &oldest)?;
            n += 1;
        }
        tx.execute("DELETE FROM target WHERE cve IN (SELECT cve FROM notice WHERE published < ?1)", [&oldest])?;
        tx.execute("DELETE FROM notice WHERE published < ?1", [&oldest])?;
        tx.commit()?;
        Ok((tag, if since.is_some() { "incremental" } else { "full" }, n))
    }

    pub fn put(tx: &Transaction, eco: &str, r: &Record) -> Result<()> {
        if r.withdrawn.is_some() {
            return Ok(());
        }
        let mut any = false;
        for a in &r.affected {
            let Some(p) = &a.package else { continue };
            if p.ecosystem.split(':').next() != Some(eco) {
                continue;
            }
            any = true;
            let ranges: Vec<_> = a.ranges.iter().filter(|r| r.kind != "GIT").collect();
            tx.prepare_cached("INSERT INTO affected VALUES(?1,?2,?3,?4,?5)")?.execute(params![
                eco,
                normalize(eco, &p.name),
                r.id,
                serde_json::to_string(&ranges)?,
                serde_json::to_string(&a.versions)?
            ])?;
        }
        if any {
            let (level, score) = r.level();
            let text = if r.summary.is_empty() { r.details.lines().next().unwrap_or("") } else { &r.summary };
            let text: String = text.chars().take(300).collect();
            tx.prepare_cached("INSERT OR REPLACE INTO vuln VALUES(?1,?2,?3,?4,?5)")?.execute(params![
                r.id,
                serde_json::to_string(&r.aliases)?,
                text,
                serde_json::to_string(&level)?,
                score
            ])?;
        }
        Ok(())
    }

    /// Cập nhật một hệ sinh thái trong một giao dịch: đứt mạng giữa chừng thì dữ
    /// liệu cũ còn nguyên.
    pub fn update(&mut self, eco: &str, now: i64) -> Result<Updated> {
        let since = self.since(eco)?;
        let (newest, changed) = changes(eco, since.as_deref())?;
        let done = |mode, records| Updated { ecosystem: eco.into(), mode, records };
        // Tải xong mới mở giao dịch, để không giữ khoá ghi trong lúc chờ mạng.
        let (records, pack) = match &changed {
            Some(ids) => (fetch_all(eco, ids)?, None),
            None => (vec![], Some(download(&format!("{BASE}/{eco}/all.zip"))?)),
        };
        let tx = self.conn.transaction()?;
        let out = match changed {
            Some(ids) if ids.is_empty() => done("none", 0),
            Some(_) => {
                for r in &records {
                    tx.execute("DELETE FROM affected WHERE id=?1 AND eco=?2", [&r.id, eco])?;
                    Self::put(&tx, eco, r)?;
                }
                done("incremental", records.len())
            }
            None => {
                tx.execute("DELETE FROM affected WHERE eco=?1", [eco])?;
                done("full", full(eco, &tx, pack.unwrap())?)
            }
        };
        tx.execute("INSERT OR REPLACE INTO source VALUES(?1,?2,?3)", params![eco, newest, now])?;
        tx.commit()?;
        Ok(out)
    }
}

fn get(url: &str) -> Result<impl Read + use<>> {
    let mut last = None;
    for wait in [0, 1, 3] {
        std::thread::sleep(std::time::Duration::from_secs(wait));
        match ureq::get(url).header("User-Agent", "osv-mirror-client").call() {
            Ok(r) => return Ok(r.into_body().into_reader()),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap()).with_context(|| format!("Không tải được {url}"))
}

/// Mốc mới nhất và các mã đã đổi từ `since`; `None` nghĩa là cần tải cả gói.
fn changes(eco: &str, since: Option<&str>) -> Result<(String, Option<Vec<String>>)> {
    // Danh sách xếp mới nhất trước nên dừng được sớm, không phải tải hết.
    let mut newest = String::new();
    let mut ids = vec![];
    for line in BufReader::new(get(&format!("{BASE}/{eco}/modified_id.csv"))?).lines() {
        let line = line?;
        let Some((time, id)) = line.split_once(',') else { continue };
        if newest.is_empty() {
            newest = time.into();
        }
        let Some(since) = since else { return Ok((newest, None)) };
        if stamp(time) <= stamp(since) {
            break;
        }
        ids.push(id.to_string());
        if ids.len() > INCREMENTAL_MAX {
            return Ok((newest, None));
        }
    }
    if newest.is_empty() {
        bail!("Danh sách của {eco} trống");
    }
    Ok((newest, Some(ids)))
}

fn fetch_all(eco: &str, ids: &[String]) -> Result<Vec<Record>> {
    let one = |id: &str| {
        serde_json::from_reader(BufReader::new(get(&format!("{BASE}/{eco}/{id}.json"))?)).with_context(|| id.to_string())
    };
    Ok(parallel(ids, 8, one)?.into_iter().map(|r| r.1).collect())
}

/// Chạy song song có giới hạn; trả kèm vị trí vì thứ tự xong không cố định.
fn parallel<T: Send>(items: &[String], width: usize, run: impl Fn(&str) -> Result<T> + Sync) -> Result<Vec<(usize, T)>> {
    let queue = Mutex::new(items.iter().enumerate());
    let out = Mutex::new(vec![]);
    std::thread::scope(|s| {
        let jobs: Vec<_> = (0..width)
            .map(|_| {
                s.spawn(|| -> Result<()> {
                    loop {
                        let Some((i, item)) = queue.lock().unwrap().next() else { return Ok(()) };
                        let r = run(item)?;
                        out.lock().unwrap().push((i, r));
                    }
                })
            })
            .collect();
        jobs.into_iter().try_for_each(|j| j.join().unwrap())
    })?;
    Ok(out.into_inner().unwrap())
}

/// Qua file tạm, không giữ gói (npm hơn 200 MB) trong RAM.
fn download(url: &str) -> Result<std::fs::File> {
    let mut tmp = tempfile()?;
    std::io::copy(&mut get(url)?, &mut tmp)?;
    tmp.rewind()?;
    Ok(tmp)
}

/// Các bản ghi trong một gói thay đổi của CVE List; `None` là CVE đã bị rút.
fn notices(url: &str) -> Result<Vec<(String, Option<Notice>)>> {
    let mut zip = zip::ZipArchive::new(BufReader::new(download(url)?))?;
    let mut out = vec![];
    let mut text = String::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let name = f.name()?.into_owned();
        let Some(id) = name.rsplit('/').next().and_then(|n| n.strip_suffix(".json")).filter(|n| n.starts_with("CVE-")) else { continue };
        text.clear();
        f.read_to_string(&mut text)?;
        out.push((id.to_string(), intel::parse(&serde_json::from_str(&text).with_context(|| name.clone())?)));
    }
    Ok(out)
}

/// Số ngày từ 1970-01-01 (lịch Gregory), theo thuật toán của Howard Hinnant.
fn day(s: &str) -> Option<i64> {
    let mut p = s.splitn(3, '-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    let y = if m <= 2 { y - 1 } else { y };
    let (era, doy) = (y.div_euclid(400), (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1);
    let yoe = y - era * 400;
    Some(era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468)
}

fn date(days: i64) -> String {
    let z = days + 719468;
    let (era, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}", yoe + era * 400 + i64::from(m <= 2))
}

fn full(eco: &str, tx: &Transaction, pack: std::fs::File) -> Result<usize> {
    let mut zip = zip::ZipArchive::new(BufReader::new(pack))?;
    let mut n = 0;
    let mut text = String::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let name = f.name()?.into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        text.clear();
        f.read_to_string(&mut text)?;
        let r: Record = serde_json::from_str(&text).with_context(|| name)?;
        Db::put(tx, eco, &r)?;
        n += 1;
    }
    if n == 0 {
        bail!("Gói {eco} trống");
    }
    Ok(n)
}

/// File tạm đã gỡ tên khỏi thư mục: tự biến mất khi đóng, kể cả khi bị tắt ngang.
fn tempfile() -> Result<std::fs::File> {
    let path = std::env::temp_dir().join(format!("esu-sec-{}-{:?}", std::process::id(), std::thread::current().id()));
    let f = std::fs::File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(path)?;
    Ok(f)
}

#[cfg(test)]
pub(crate) fn seeded(records: &[(&str, serde_json::Value)]) -> Db {
    let mut db = Db::memory().unwrap();
    let tx = db.conn.transaction().unwrap();
    for (eco, r) in records {
        Db::put(&tx, eco, &serde_json::from_value(r.clone()).unwrap()).unwrap();
        tx.execute("INSERT OR REPLACE INTO source VALUES(?1,'',1)", [eco]).unwrap();
    }
    tx.commit().unwrap();
    db
}

#[cfg(test)]
pub(crate) fn seed_intel(db: &mut Db, records: &[serde_json::Value], kev: &str, epss: (&str, f64)) {
    let tx = db.conn.transaction().unwrap();
    for r in records {
        let n = intel::parse(r);
        Db::put_notice(&tx, r["cveMetadata"]["cveId"].as_str().unwrap(), n.as_ref(), "2026-01-01").unwrap();
    }
    tx.execute("INSERT INTO kev VALUES(?1,'2026-12-01',1)", [kev]).unwrap();
    tx.execute("INSERT INTO epss VALUES(?1,?2)", params![epss.0, epss.1]).unwrap();
    tx.commit().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_stamps() {
        assert_eq!(normalize("PyPI", "Foo__Bar.baz"), "foo-bar-baz");
        assert!(stamp("2026-01-01T00:00:16Z") < stamp("2026-01-01T00:00:16.04Z"));
    }

    #[test]
    fn reads_while_another_process_writes() {
        let p = std::env::temp_dir().join(format!("esu-sec-lock-{}.db", std::process::id()));
        assert!(Db::open_read(&p).is_err());
        let mut w = Db::open(&p).unwrap();
        let tx = w.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive).unwrap();
        tx.execute("INSERT INTO source VALUES('Go','',1)", []).unwrap();
        // Đang ghi dở: đọc được ngay và chỉ thấy dữ liệu cũ.
        assert!(Db::open_read(&p).unwrap().sources().unwrap().is_empty());
        tx.commit().unwrap();
        assert_eq!(Db::open_read(&p).unwrap().sources().unwrap().len(), 1);
        for ext in ["db", "db-wal", "db-shm"] {
            let _ = std::fs::remove_file(p.with_extension(ext));
        }
    }

    #[test]
    fn briefings_from_the_documented_response() {
        let page: BriefingPage = serde_json::from_str(r#"{"result":{"briefings":[{"cves":["CVE-2026-1234"],"dateModified":"2026-12-01",
            "datePublished":"2026-12-01","lastReviewed":"2026-12-01","mitigationAvailable":true,"recommendedAction":"a","risk":"r",
            "slug":"s","summary":"m","tags":["RCE"],"title":"t"}],"totalCount":14},"success":true}"#).unwrap();
        let mut db = Db::memory().unwrap();
        db.put_briefings(&page.result.briefings).unwrap();
        let b = db.briefing(["GHSA-x".to_string(), "CVE-2026-1234".to_string()].iter()).unwrap().unwrap();
        assert_eq!((b.recommended_action.as_str(), b.main_action), ("a", None));
        assert_eq!(db.briefing(["CVE-2026-1".to_string()].iter()).unwrap(), None);
    }

    #[test]
    fn calendar() {
        for (s, n) in [("1970-01-01", 0), ("2000-02-29", 11016), ("2026-12-23", 20810), ("2027-01-01", 20819)] {
            assert_eq!((day(s), date(n).as_str()), (Some(n), s));
        }
        assert_eq!(day("rác"), None);
    }

    #[test]
    fn keeps_osv_data_when_upgrading_from_schema_1() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE source(eco TEXT PRIMARY KEY, modified TEXT, checked INTEGER); INSERT INTO source VALUES('Go','x',1); PRAGMA user_version=1;").unwrap();
        assert_eq!(Db::init(c).unwrap().sources().unwrap(), [("Go".into(), 1)]);
    }

    #[test]
    fn withdrawn_is_not_stored() {
        let r = |w: Option<&str>| serde_json::json!({"id":"X-1","withdrawn":w,"affected":[{"package":{"ecosystem":"npm","name":"a"},"versions":["1.0.0"]}]});
        assert_eq!(seeded(&[("npm", r(None))]).lookup("npm", "a").unwrap().len(), 1);
        assert_eq!(seeded(&[("npm", r(Some("2026")))]).lookup("npm", "a").unwrap().len(), 0);
    }
}
