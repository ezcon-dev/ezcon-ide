//! So sánh phiên bản theo luật của từng hệ sinh thái.
//! Không hiểu phiên bản thì trả `None`; nơi gọi phải báo ra, không được bỏ qua.
use std::cmp::Ordering;

pub fn compare(ecosystem: &str, a: &str, b: &str) -> Option<Ordering> {
    match ecosystem {
        "PyPI" => Some(Pep440::parse(a)?.cmp(&Pep440::parse(b)?)),
        "Packagist" => Some(composer(a)?.cmp(&composer(b)?)),
        _ => Some(Semver::parse(a)?.cmp(&Semver::parse(b)?)),
    }
}

#[derive(PartialEq, Eq)]
struct Semver {
    core: [u64; 3],
    pre: Vec<Ident>,
}

/// Thứ tự biến thể chính là luật SemVer: số nhỏ hơn chữ.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Num(u64),
    Text(String),
}

impl Semver {
    fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches(['v', '=']);
        let s = s.split('+').next()?;
        let (core, pre) = s.split_once('-').map_or((s, None), |(c, p)| (c, Some(p)));
        let mut out = [0; 3];
        let mut n = 0;
        for part in core.split('.') {
            *out.get_mut(n)? = part.parse().ok()?;
            n += 1;
        }
        let pre = pre.map_or(vec![], |p| {
            p.split('.').map(|i| i.parse().map_or_else(|_| Ident::Text(i.into()), Ident::Num)).collect()
        });
        Some(Self { core: out, pre })
    }
}

impl Ord for Semver {
    fn cmp(&self, o: &Self) -> Ordering {
        self.core.cmp(&o.core).then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => self.pre.cmp(&o.pre),
        })
    }
}
impl PartialOrd for Semver {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// PEP 440. `pre`: dev-không-kèm-pre đứng trước a/b/rc, bản chính thức đứng sau.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Pep440 {
    epoch: u64,
    release: Vec<u64>,
    pre: (u8, u64),
    post: Option<u64>,
    /// Không có `.devN` thì lớn hơn có.
    dev: u64,
    local: Vec<Ident>,
}

impl Pep440 {
    fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_lowercase();
        let s = s.strip_prefix('v').unwrap_or(&s);
        let (s, local) = s.split_once('+').map_or((s, ""), |(a, b)| (a, b));
        let (epoch, s) = match s.split_once('!') {
            Some((e, r)) => (e.parse().ok()?, r),
            None => (0, s),
        };
        let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
        let (rel, mut rest) = s.split_at(end);
        let mut release: Vec<u64> =
            rel.trim_end_matches('.').split('.').map(str::parse).collect::<Result<_, _>>().ok()?;
        while release.len() > 1 && release.last() == Some(&0) {
            release.pop();
        }
        let (mut pre, mut post, mut dev) = (None, None, None);
        while !rest.is_empty() {
            rest = rest.trim_start_matches(['.', '-', '_']);
            let word = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
            let (tag, tail) = rest.split_at(word);
            let tail = tail.trim_start_matches(['.', '-', '_']);
            let digits = tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len());
            let (num, next) = tail.split_at(digits);
            let n = if num.is_empty() { 0 } else { num.parse().ok()? };
            match tag {
                "a" | "alpha" => pre = Some((1, n)),
                "b" | "beta" => pre = Some((2, n)),
                "rc" | "c" | "pre" | "preview" => pre = Some((3, n)),
                "post" | "rev" | "r" => post = Some(n),
                "" if !num.is_empty() => post = Some(n),
                "dev" => dev = Some(n),
                _ => return None,
            }
            rest = next;
        }
        let pre = pre.unwrap_or(if dev.is_some() && post.is_none() { (0, 0) } else { (4, 0) });
        let local = local
            .split(['.', '-', '_'])
            .filter(|p| !p.is_empty())
            .map(|p| p.parse().map_or_else(|_| Ident::Text(p.into()), Ident::Num))
            .collect();
        Some(Self { epoch, release, pre, post, dev: dev.unwrap_or(u64::MAX), local })
    }
}

/// Composer: số, rồi độ ổn định (dev < alpha < beta < RC < chính thức < patch).
fn composer(s: &str) -> Option<(Vec<u64>, u8, u64)> {
    let s = s.trim().to_lowercase();
    let s = s.strip_prefix('v').unwrap_or(&s).split('+').next()?.to_string();
    let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
    let (num, tail) = s.split_at(end);
    let mut nums: Vec<u64> =
        num.trim_end_matches('.').split('.').map(str::parse).collect::<Result<_, _>>().ok()?;
    while nums.len() > 1 && nums.last() == Some(&0) {
        nums.pop();
    }
    let tail = tail.trim_start_matches(['-', '.', '_']);
    let word = tail.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(tail.len());
    let stage = match &tail[..word] {
        "dev" => 0,
        "alpha" | "a" => 1,
        "beta" | "b" => 2,
        "rc" => 3,
        "" | "stable" => 4,
        "patch" | "pl" | "p" => 5,
        _ => return None,
    };
    let n = tail[word..].trim_start_matches(['-', '.']);
    Some((nums, stage, if n.is_empty() { 0 } else { n.split(['.', '-']).next()?.parse().ok()? }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ascending(eco: &str, list: &[&str]) {
        for (i, a) in list.iter().enumerate() {
            for (j, b) in list.iter().enumerate() {
                assert_eq!(compare(eco, a, b), Some(i.cmp(&j)), "{eco}: {a} với {b}");
            }
        }
    }

    #[test]
    fn semver() {
        ascending("npm", &["0", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta.2", "1.0.0-beta.11", "1.0.0-rc.1", "1.0.0", "1.2", "1.10.0"]);
        ascending("Go", &["v0.0.0-20190101000000-abcdefabcdef", "v0.0.0-20240101000000-abcdefabcdef", "v0.29.0", "v0.31.0", "v2.0.0+incompatible"]);
        assert_eq!(compare("npm", "1.0.0+a", "1.0.0+b"), Some(Ordering::Equal));
        assert_eq!(compare("npm", "latest", "1.0.0"), None);
    }

    #[test]
    fn pep440() {
        ascending("PyPI", &["1.0.dev1", "1.0a1.dev1", "1.0a1", "1.0b2", "1.0rc1", "1.0", "1.0+local.1", "1.0.post1", "1.1", "1.10", "1!0.5"]);
        assert_eq!(compare("PyPI", "1.0", "1.0.0"), Some(Ordering::Equal));
        assert_eq!(compare("PyPI", "1.0-1", "1.0.post1"), Some(Ordering::Equal));
        assert_eq!(compare("PyPI", "2004d", "1.0"), None);
    }

    #[test]
    fn composer_order() {
        ascending("Packagist", &["1.0.0-dev", "1.0.0-alpha1", "1.0.0-beta2", "1.0.0-RC1", "v1.0.0", "1.0.0-p1", "1.0.1", "6.4.10.1"]);
    }
}
