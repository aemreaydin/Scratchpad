use std::cmp::Ordering;
use std::fmt;

/// Strict pure SemVer 2.0.0 version (rejects `+build` metadata to match `Packager.toml`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        }) {
            return Err(format!("invalid SemVer '{raw}'"));
        }
        let s = raw.trim();
        let s = s.strip_prefix('v').unwrap_or(s);
        if s.is_empty()
            || s.len() > 64
            || s.contains('+')
            || !s.bytes().all(|b| (0x21..=0x7E).contains(&b))
        {
            return Err(format!("invalid SemVer '{raw}'"));
        }
        let (core, pre_raw) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let mut parts = core.split('.');
        let major = parse_numeric_part(parts.next(), "major", raw)?;
        let minor = parse_numeric_part(parts.next(), "minor", raw)?;
        let patch = parse_numeric_part(parts.next(), "patch", raw)?;
        if parts.next().is_some() {
            return Err(format!("too many numeric components in SemVer '{raw}'"));
        }

        let mut pre = Vec::new();
        if let Some(p) = pre_raw {
            if p.is_empty() {
                return Err(format!("empty prerelease suffix in SemVer '{raw}'"));
            }
            for (count, ident) in p.split('.').enumerate() {
                if count >= 8
                    || ident.is_empty()
                    || ident.len() > 32
                    || !ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(format!(
                        "invalid prerelease identifier '{ident}' in '{raw}'"
                    ));
                }
                if ident.bytes().all(|b| b.is_ascii_digit()) {
                    if ident.len() > 1 && ident.starts_with('0') {
                        return Err(format!(
                            "leading zero in numeric prerelease identifier '{ident}'"
                        ));
                    }
                    let val = ident
                        .parse::<u64>()
                        .map_err(|_| format!("prerelease number overflow in '{raw}'"))?;
                    pre.push(PreIdent::Numeric(val));
                } else {
                    pre.push(PreIdent::AlphaNum(ident.to_owned()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

fn parse_numeric_part(part: Option<&str>, label: &str, raw: &str) -> Result<u64, String> {
    let p = part.ok_or_else(|| format!("missing {label} component in SemVer '{raw}'"))?;
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid {label} component '{p}' in SemVer '{raw}'"));
    }
    if p.len() > 1 && p.starts_with('0') {
        return Err(format!(
            "leading zero in {label} component '{p}' of '{raw}'"
        ));
    }
    p.parse::<u64>()
        .map_err(|_| format!("{label} component overflow in SemVer '{raw}'"))
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_pre(&self.pre, &other.pre))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_pre(a: &[PreIdent], b: &[PreIdent]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (x, y) in a.iter().zip(b.iter()) {
        let ord = match (x, y) {
            (PreIdent::Numeric(xn), PreIdent::Numeric(yn)) => xn.cmp(yn),
            (PreIdent::Numeric(_), PreIdent::AlphaNum(_)) => Ordering::Less,
            (PreIdent::AlphaNum(_), PreIdent::Numeric(_)) => Ordering::Greater,
            (PreIdent::AlphaNum(xs), PreIdent::AlphaNum(ys)) => xs.as_bytes().cmp(ys.as_bytes()),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            f.write_str("-")?;
            for (i, ident) in self.pre.iter().enumerate() {
                if i > 0 {
                    f.write_str(".")?;
                }
                match ident {
                    PreIdent::Numeric(n) => write!(f, "{n}")?,
                    PreIdent::AlphaNum(s) => f.write_str(s)?,
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_precedence_matches_spec() {
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "1.1.0",
            "2.0.0",
        ];
        let parsed: Vec<SemVer> = ordered.iter().map(|s| SemVer::parse(s).unwrap()).collect();
        for w in parsed.windows(2) {
            assert!(w[0] < w[1], "expected {} < {}", w[0], w[1]);
        }
    }

    #[test]
    fn rejects_invalid_or_build_metadata() {
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.2.3+abc",
            "1.2.3-",
            "1.2.3-01",
            "1.2.3-a..b",
            "1.2.3-a_b",
        ] {
            assert!(SemVer::parse(bad).is_err(), "should reject '{bad}'");
        }
    }
}
