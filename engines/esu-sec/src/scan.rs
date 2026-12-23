//! Ghép lockfile với cơ sở dữ liệu thành báo cáo cho IDE.
use crate::db::{Briefing, Db, Exploited, INTEL, Vuln};
use crate::intel::Via;
use crate::lock::{self, Kind};
use crate::osv::{Level, Verdict, evaluate};
use crate::version::compare;
use anyhow::Result;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Serialize, Debug)]
pub struct Report {
    pub protocol: u32,
    pub engine: &'static str,
    pub root: PathBuf,
    pub files: usize,
    pub packages: usize,
    pub findings: Vec<Finding>,
    /// CVE mới công bố mà OSV chưa có bản ghi. Chưa chắc chắn như `findings`.
    pub early: Vec<Early>,
    /// Những gì KHÔNG kiểm tra được. Trống mới có nghĩa là đã quét đủ.
    pub gaps: Vec<Gap>,
    /// Lúc dữ liệu từng hệ sinh thái được kiểm tra gần nhất (giây Unix).
    pub database: Vec<(String, i64)>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Finding {
    /// Mã CVE nếu có, không thì mã GHSA, GO, MAL...
    pub id: String,
    pub aliases: Vec<String>,
    pub level: Level,
    pub score: Option<f32>,
    pub summary: String,
    pub ecosystem: &'static str,
    pub package: String,
    pub version: String,
    pub fixed: Option<String>,
    pub dev: bool,
    pub files: Vec<PathBuf>,
    /// Đang bị khai thác ngoài thực tế (CISA KEV).
    pub exploited: Option<Exploited>,
    /// Xác suất bị khai thác trong 30 ngày tới, từ 0 đến 1 (FIRST EPSS).
    pub epss: Option<f32>,
    pub briefing: Option<Briefing>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Early {
    pub id: String,
    pub title: String,
    pub level: Level,
    pub score: Option<f32>,
    pub published: String,
    pub ecosystem: &'static str,
    pub package: String,
    pub version: String,
    pub fixed: Option<String>,
    pub via: Via,
    /// `false`: bản ghi không cho biết phiên bản này có dính không.
    pub version_confirmed: bool,
    pub files: Vec<PathBuf>,
    pub exploited: Option<Exploited>,
    pub epss: Option<f32>,
    pub briefing: Option<Briefing>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Gap {
    pub file: PathBuf,
    pub reason: String,
}

pub fn scan(root: &Path, db: &Db, local_go: Option<&str>) -> Result<Report> {
    let database = db.sources()?;
    let mut report = Report {
        protocol: crate::PROTOCOL,
        engine: env!("CARGO_PKG_VERSION"),
        root: root.into(),
        files: 0,
        packages: 0,
        findings: vec![],
        early: vec![],
        gaps: vec![],
        database,
    };
    for s in INTEL.iter().filter(|s| !report.database.iter().any(|(e, _)| e == *s)) {
        report.gaps.push(Gap { file: PathBuf::new(), reason: format!("Chưa có dữ liệu {s}, hãy chạy esu-sec update") });
    }
    let mut seen = BTreeSet::new();
    for path in lock::find(root) {
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let mut gap = |reason: String| report.gaps.push(Gap { file: rel.clone(), reason });
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let parser = match lock::kind(name) {
            Some(Kind::Parse(p)) => p,
            _ => {
                gap("Engine chưa đọc được loại file này".into());
                continue;
            }
        };
        let (deps, notes) = match lock::parse(&path, parser) {
            Ok(v) => v,
            Err(e) => {
                gap(format!("{e:#}"));
                continue;
            }
        };
        notes.into_iter().for_each(&mut gap);
        report.files += 1;
        if let Some(d) = deps.first()
            && !report.database.iter().any(|(e, _)| e == d.eco)
        {
            gap(format!("Chưa có dữ liệu {}, hãy chạy esu-sec update", d.eco));
            continue;
        }
        for mut d in deps {
            // Go tự dùng toolchain mới hơn nếu máy có, nên xét bản thật sự dùng để build.
            if d.name == "stdlib"
                && let Some(l) = local_go
                && compare("Go", l, &d.version) == Some(Ordering::Greater)
            {
                d.version = l.into();
            }
            seen.insert((d.eco, d.name.clone(), d.version.clone()));
            let mut hits = vec![];
            let known = db.lookup(d.eco, &d.name)?;
            for (v, via, published) in db.notices(d.eco, &d.name)? {
                // OSV đã xét CVE này cho gói này thì tin OSV.
                if known.iter().any(|k| k.id == v.id || k.aliases.contains(&v.id)) {
                    continue;
                }
                let (version_confirmed, fixed) = match evaluate(d.eco, &d.version, &v.ranges, &v.versions) {
                    Verdict::Safe => continue,
                    Verdict::Affected { fixed } => (true, fixed),
                    Verdict::Unknown => (false, None),
                };
                let same = report.early.iter_mut().find(|f| {
                    f.id == v.id && f.package == d.name && f.version == d.version && f.ecosystem == d.eco
                });
                if let Some(f) = same {
                    // Một CVE có thể nêu cùng gói nhiều lần: giữ bằng chứng chắc nhất.
                    f.via = f.via.max(via);
                    f.version_confirmed |= version_confirmed;
                    f.fixed = f.fixed.take().or(fixed);
                    if f.files.last() != Some(&rel) {
                        f.files.push(rel.clone());
                    }
                    continue;
                }
                let (exploited, epss) = db.threat([&v.id].into_iter())?;
                report.early.push(Early {
                    briefing: db.briefing([&v.id].into_iter())?,
                    id: v.id,
                    title: v.summary,
                    level: v.level,
                    score: v.score,
                    published,
                    ecosystem: d.eco,
                    package: d.name.clone(),
                    version: d.version.clone(),
                    fixed,
                    via,
                    version_confirmed,
                    files: vec![rel.clone()],
                    exploited,
                    epss,
                });
            }
            for v in known {
                match evaluate(d.eco, &d.version, &v.ranges, &v.versions) {
                    Verdict::Safe => {}
                    Verdict::Affected { fixed } => hits.push((v, fixed)),
                    Verdict::Unknown => gap(format!("Không so được {} {} với {}", d.name, d.version, v.id)),
                }
            }
            for (v, fixed) in merge(d.eco, hits) {
                let same = report.findings.iter_mut().find(|f| {
                    f.id == v.id && f.package == d.name && f.version == d.version && f.ecosystem == d.eco
                });
                if let Some(f) = same {
                    f.dev &= d.dev;
                    f.files.push(rel.clone());
                    continue;
                }
                let (exploited, epss) = db.threat(v.aliases.iter().chain([&v.id]))?;
                report.findings.push(Finding {
                    briefing: db.briefing(v.aliases.iter().chain([&v.id]))?,
                    exploited,
                    epss,
                    id: v.id,
                    aliases: v.aliases,
                    level: v.level,
                    score: v.score,
                    summary: v.summary,
                    ecosystem: d.eco,
                    package: d.name.clone(),
                    version: d.version.clone(),
                    fixed,
                    dev: d.dev,
                    files: vec![rel.clone()],
                });
            }
        }
    }
    report.packages = seen.len();
    report.findings.sort_by(|a, b| {
        // Đang bị khai thác đứng trước mọi mức độ; cùng mức thì xét xác suất bị khai thác.
        (b.exploited.is_some(), b.level, a.dev, b.epss.unwrap_or(0.0), b.score.unwrap_or(0.0))
            .partial_cmp(&(a.exploited.is_some(), a.level, b.dev, a.epss.unwrap_or(0.0), a.score.unwrap_or(0.0)))
            .unwrap_or(Ordering::Equal)
            .then_with(|| (&a.package, &a.id).cmp(&(&b.package, &b.id)))
    });
    report.early.sort_by(|a, b| {
        (b.exploited.is_some(), b.version_confirmed, b.via, b.level)
            .cmp(&(a.exploited.is_some(), a.version_confirmed, a.via, a.level))
            .then_with(|| (&a.package, &a.id).cmp(&(&b.package, &b.id)))
    });
    Ok(report)
}

/// GO-…, GHSA-… và CVE-… thường là cùng một lỗ hổng: gộp theo bí danh, lấy mức
/// cao nhất, và bản vá cao nhất để chắc chắn đã hết.
fn merge(eco: &str, hits: Vec<(Vuln, Option<String>)>) -> Vec<(Vuln, Option<String>)> {
    // OSV đôi khi khai hai CVE khác nhau là bí danh của nhau (guzzle, Drupal). Khi đó chúng ra
    // một mục, nhưng mọi mã đều còn trong `aliases`.
    let mut groups: Vec<(BTreeSet<String>, Vuln, Option<String>)> = vec![];
    for (v, fixed) in hits {
        let mut ids: BTreeSet<String> = v.aliases.iter().cloned().chain([v.id.clone()]).collect();
        let mut cur = (v, fixed);
        // Một bản ghi có thể nối hai nhóm đã có, nên gộp hết các nhóm giao nhau.
        while let Some(i) = groups.iter().position(|g| !g.0.is_disjoint(&ids)) {
            let (gi, gv, gf) = groups.swap_remove(i);
            ids.extend(gi);
            cur.1 = match (cur.1, gf) {
                (Some(a), Some(b)) => Some(if compare(eco, &a, &b) == Some(Ordering::Less) { b } else { a }),
                (a, b) => a.or(b),
            };
            if gv.level > cur.0.level || (gv.level == cur.0.level && gv.score > cur.0.score) {
                (cur.0.level, cur.0.score) = (gv.level, gv.score);
            }
            if cur.0.summary.is_empty() {
                cur.0.summary = gv.summary;
            }
        }
        groups.push((ids, cur.0, cur.1));
    }
    groups
        .into_iter()
        .map(|(ids, mut v, f)| {
            let rank = |s: &&String| (!s.starts_with("CVE-"), !s.starts_with("GHSA-"), (*s).clone());
            v.id = ids.iter().min_by_key(rank).unwrap().clone();
            v.aliases = ids.into_iter().filter(|i| *i != v.id).collect();
            (v, f)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn end_to_end() {
        let d = std::env::temp_dir().join(format!("esu-sec-e2e-{}", std::process::id()));
        std::fs::create_dir_all(d.join("b/node_modules/x")).unwrap();
        std::fs::write(d.join("go.mod"), "module m\ngo 1.20\nrequire golang.org/x/crypto v0.29.0\n").unwrap();
        std::fs::write(d.join("b/go.mod"), "module b\nrequire golang.org/x/crypto v0.29.0\n").unwrap();
        std::fs::write(d.join("b/node_modules/x/package-lock.json"), "hỏng").unwrap();
        std::fs::write(d.join("Gemfile.lock"), "").unwrap();
        std::fs::write(d.join("package-lock.json"), "{hỏng").unwrap();
        std::fs::write(d.join("pubspec.lock"), "packages:\n  a:\n    source: hosted\n    version: \"1.0.0\"\n").unwrap();
        let rec = |id: &str, al: &[&str], pkg: &str, fixed: &str, sev: Option<&str>| {
            ("Go", json!({"id":id,"aliases":al,"summary":"s","database_specific":{"severity":sev},"affected":[{"package":{"ecosystem":"Go","name":pkg},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":fixed}]}]}]}))
        };
        let mut db = crate::db::seeded(&[
            rec("GO-2024-3321", &["CVE-2024-45337", "GHSA-v778-237x-gjrc"], "golang.org/x/crypto", "0.31.0", None),
            rec("GHSA-v778-237x-gjrc", &["CVE-2024-45337"], "golang.org/x/crypto", "0.31.0", Some("CRITICAL")),
            rec("GO-1", &[], "golang.org/x/crypto", "0.20.0", None),
            rec("GO-2", &[], "stdlib", "1.22.0", None),
        ]);
        let cve = |id: &str, purl: &str, end: &str| {
            json!({"cveMetadata":{"cveId":id,"state":"PUBLISHED","datePublished":"2026-12-23"},"containers":{"cna":{"title":"mới",
                "affected":[{"packageURL":purl,"versions":[{"version":"0","lessThan":end,"status":"affected"}]}]}}})
        };
        crate::db::seed_intel(&mut db, &[
            cve("CVE-2026-9", "pkg:golang/golang.org/x/crypto/ssh", "0.40.0"),
            cve("CVE-2026-8", "pkg:golang/golang.org/x/crypto", "0.10.0"),
            cve("CVE-2026-7", "pkg:golang/golang.org/x/crypto/v2", "9.0.0"),
            // OSV đã có mã này rồi nên không được báo lần nữa.
            cve("CVE-2024-45337", "pkg:golang/golang.org/x/crypto", "0.99.0"),
        ], "CVE-2024-45337", ("CVE-2024-45337", 0.5));
        let r = scan(&d, &db, Some("1.23.1")).unwrap();
        let early: Vec<_> = r.early.iter().map(|e| (e.id.as_str(), e.version_confirmed, e.files.len())).collect();
        assert_eq!(early, [("CVE-2026-9", true, 2)]);
        assert_eq!((r.findings[0].epss, r.findings[0].exploited.as_ref().map(|e| e.ransomware)), (Some(0.5), Some(true)));
        assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
        let f = &r.findings[0];
        assert_eq!((f.id.as_str(), f.level, f.fixed.as_deref(), f.files.len()), ("CVE-2024-45337", Level::Critical, Some("0.31.0"), 2));
        // 3 file không đọc được và 3 nguồn bổ sung chưa tải.
        assert_eq!(r.gaps.len(), 6, "{:?}", r.gaps);
        // Không có Go mới hơn trên máy thì stdlib 1.20 bị tính là dính.
        assert_eq!(scan(&d, &db, None).unwrap().findings.len(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }
}
