use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PrereleaseIdent {
    Numeric(u64),
    AlphaNum(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    prerelease: Option<Vec<PrereleaseIdent>>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl SemVer {
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim().trim_start_matches(['v', 'V']);
        let without_build = trimmed.split('+').next()?;
        let (core, pre_str) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }

        let prerelease = match pre_str {
            Some(p) => {
                if p.is_empty() {
                    return None;
                }
                let mut idents = Vec::new();
                for part in p.split('.') {
                    if part.is_empty()
                        || !part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        return None;
                    }
                    if part.bytes().all(|b| b.is_ascii_digit()) {
                        if part.len() > 1 && part.starts_with('0') {
                            return None;
                        }
                        idents.push(PrereleaseIdent::Numeric(part.parse().ok()?));
                    } else {
                        idents.push(PrereleaseIdent::AlphaNum(part.to_string()));
                    }
                }
                Some(idents)
            }
            None => None,
        };

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.prerelease.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_and_prefixes() {
        let v1 = SemVer::parse("v0.1.0").unwrap();
        let v2 = SemVer::parse("0.2.0").unwrap();
        let v3 = SemVer::parse("v0.2.1").unwrap();
        let v4 = SemVer::parse("V1.0.0-beta.1").unwrap();
        assert!(v1 < v2);
        assert!(v2 < v3);
        assert!(v3 < v4);
        assert!(SemVer::parse("invalid").is_none());
    }

    #[test]
    fn semver_prerelease_precedence() {
        let pre = SemVer::parse("1.0.5-alpha.1").unwrap();
        let stable = SemVer::parse("1.0.5").unwrap();
        assert!(pre < stable);
        assert_ne!(pre, stable);
        assert!(pre.is_prerelease());
        assert!(!stable.is_prerelease());

        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        let parsed: Vec<SemVer> = ordered.iter().map(|s| SemVer::parse(s).unwrap()).collect();
        for pair in parsed.windows(2) {
            assert!(pair[0] < pair[1], "expected {:?} < {:?}", pair[0], pair[1]);
        }

        assert_eq!(
            SemVer::parse("1.0.5+build.1"),
            SemVer::parse("1.0.5+build.2")
        );
        assert!(SemVer::parse("1.0.5-").is_none());
        assert!(SemVer::parse("1.0.5-alpha..1").is_none());
        assert!(SemVer::parse("1.0.5-01").is_none());
    }
}
