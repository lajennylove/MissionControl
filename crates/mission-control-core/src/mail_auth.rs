//! The sender-authentication checks of the health report and the mail tester (MC-T49, round 4):
//! SPF, DKIM and DMARC for the sending domain, looked up from this server's own DNS
//! ([`crate::dns`]), and the local checks of a message's headers. No external service is asked.
//! A check is Pass, Warn or Fail; the score is the mean of Pass (1), Warn (0.5) and Fail (0).

use crate::dns;

/// How a check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Good.
    Pass,
    /// Works, but could be better.
    Warn,
    /// Missing or wrong.
    Fail,
}

impl Verdict {
    /// The check's weight in the score.
    pub fn weight(self) -> f64 {
        match self {
            Self::Pass => 1.0,
            Self::Warn => 0.5,
            Self::Fail => 0.0,
        }
    }
}

/// One check, with what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What is checked (`SPF`, `DKIM`, `DMARC`, or a header check).
    pub name: String,
    /// The result.
    pub verdict: Verdict,
    /// What was found, for the owner.
    pub detail: String,
}

fn check(name: &str, verdict: Verdict, detail: impl Into<String>) -> Check {
    Check {
        name: name.to_owned(),
        verdict,
        detail: detail.into(),
    }
}

/// The score (0 to 100) of a list of checks: the mean of their weights.
pub fn score(checks: &[Check]) -> u32 {
    if checks.is_empty() {
        return 0;
    }
    let total: f64 = checks.iter().map(|c| c.verdict.weight()).sum();
    ((total / checks.len() as f64) * 100.0).round() as u32
}

/// The SPF check, from the TXT records of the domain.
pub fn spf(records: &[String]) -> Check {
    let spf: Vec<&String> = records
        .iter()
        .filter(|r| r.to_ascii_lowercase().starts_with("v=spf1"))
        .collect();
    match spf.len() {
        0 => check(
            "SPF",
            Verdict::Fail,
            "no SPF record (a TXT record starting v=spf1)",
        ),
        1 => {
            let record = spf[0].to_ascii_lowercase();
            let all = record.split_whitespace().last().unwrap_or("");
            match all {
                "-all" => check("SPF", Verdict::Pass, "SPF record found, ends with -all"),
                "~all" => check(
                    "SPF",
                    Verdict::Warn,
                    "SPF record found, ends with ~all (softfail)",
                ),
                "?all" => check(
                    "SPF",
                    Verdict::Warn,
                    "SPF record found, ends with ?all (neutral)",
                ),
                "+all" => check(
                    "SPF",
                    Verdict::Fail,
                    "SPF record found, but +all allows any server",
                ),
                _ => check(
                    "SPF",
                    Verdict::Warn,
                    "SPF record found, with no all mechanism at the end",
                ),
            }
        }
        n => check(
            "SPF",
            Verdict::Fail,
            format!("{n} SPF records: a domain may have only one"),
        ),
    }
}

/// The DMARC check, from the TXT records of `_dmarc.<domain>`.
pub fn dmarc(records: &[String]) -> Check {
    let found: Vec<&String> = records
        .iter()
        .filter(|r| r.to_ascii_lowercase().starts_with("v=dmarc1"))
        .collect();
    let Some(record) = found.first() else {
        return check("DMARC", Verdict::Fail, "no DMARC record at _dmarc.<domain>");
    };
    let policy = record
        .split(';')
        .map(str::trim)
        .find_map(|tag| tag.strip_prefix("p=").or_else(|| tag.strip_prefix("P=")))
        .unwrap_or("")
        .to_ascii_lowercase();
    match policy.as_str() {
        "reject" | "quarantine" => check("DMARC", Verdict::Pass, format!("policy p={policy}")),
        "none" => check(
            "DMARC",
            Verdict::Warn,
            "policy p=none: reports only, nothing is blocked",
        ),
        _ => check(
            "DMARC",
            Verdict::Fail,
            "the DMARC record has no valid policy (p=)",
        ),
    }
}

/// The DKIM check for `selector`, from the TXT records of `<selector>._domainkey.<domain>`.
pub fn dkim(selector: &str, records: &[String]) -> Check {
    let name = format!("DKIM ({selector})");
    let Some(record) = records
        .iter()
        .find(|r| r.to_ascii_lowercase().contains("p="))
    else {
        return check(&name, Verdict::Fail, "no DKIM key at this selector");
    };
    let key = record
        .split(';')
        .map(str::trim)
        .find_map(|tag| tag.strip_prefix("p=").or_else(|| tag.strip_prefix("P=")))
        .unwrap_or("");
    if key.is_empty() {
        check(&name, Verdict::Fail, "the DKIM key is empty (revoked)")
    } else {
        check(&name, Verdict::Pass, "DKIM key found")
    }
}

/// The DNS-based checks of `domain` with the DKIM `selector`, looked up from this server.
/// A lookup that fails says so in the check (it is not counted as a missing record).
pub fn domain_checks(domain: &str, selector: &str) -> Vec<Check> {
    let spf_check = match dns::txt(domain) {
        Ok(records) => spf(&records),
        Err(e) => check("SPF", Verdict::Fail, format!("the lookup failed: {e}")),
    };
    let dmarc_check = match dns::txt(&format!("_dmarc.{domain}")) {
        Ok(records) => dmarc(&records),
        Err(e) => check("DMARC", Verdict::Fail, format!("the lookup failed: {e}")),
    };
    let dkim_check = match dns::txt(&format!("{selector}._domainkey.{domain}")) {
        Ok(records) => dkim(selector, &records),
        Err(e) => check("DKIM", Verdict::Fail, format!("the lookup failed: {e}")),
    };
    vec![spf_check, dmarc_check, dkim_check]
}

/// The local checks of a message's headers and body, for the mail tester: the sender's domain,
/// a subject, both bodies, and the subject's length (a long subject is a spam signal).
pub fn message_checks(
    from_domain: Option<&str>,
    subject: &str,
    has_text: bool,
    has_html: bool,
) -> Vec<Check> {
    let mut out = Vec::new();
    out.push(match from_domain {
        Some(d) if d.contains('.') => check("From", Verdict::Pass, format!("sent from {d}")),
        _ => check("From", Verdict::Fail, "the sender has no domain"),
    });
    out.push(if subject.trim().is_empty() {
        check("Subject", Verdict::Fail, "no subject")
    } else if subject.chars().count() > 78 {
        check(
            "Subject",
            Verdict::Warn,
            "the subject is longer than 78 characters",
        )
    } else {
        check("Subject", Verdict::Pass, "subject set")
    });
    out.push(match (has_text, has_html) {
        (true, true) => check("Body", Verdict::Pass, "text and HTML parts"),
        (true, false) | (false, true) => check(
            "Body",
            Verdict::Warn,
            "one part only: a text and an HTML part score better",
        ),
        (false, false) => check("Body", Verdict::Fail, "no body"),
    });
    out
}

/// The domain of an address (`Name <a@b.c>` or `a@b.c`).
pub fn domain_of(address: &str) -> Option<&str> {
    let email = address
        .rsplit_once('<')
        .map(|(_, rest)| rest.trim_end_matches('>'))
        .unwrap_or(address)
        .trim();
    email
        .rsplit_once('@')
        .map(|(_, d)| d)
        .filter(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn spf_judges_the_all_mechanism_and_the_count() {
        assert_eq!(
            spf(&rec(&["v=spf1 ip4:192.0.2.1 -all"])).verdict,
            Verdict::Pass
        );
        assert_eq!(spf(&rec(&["v=spf1 ~all"])).verdict, Verdict::Warn);
        assert_eq!(spf(&rec(&["v=spf1 +all"])).verdict, Verdict::Fail);
        assert_eq!(spf(&rec(&[])).verdict, Verdict::Fail);
        assert_eq!(
            spf(&rec(&["v=spf1 -all", "v=spf1 ~all"])).verdict,
            Verdict::Fail
        );
        assert_eq!(
            spf(&rec(&["google-site-verification=x"])).verdict,
            Verdict::Fail
        );
    }

    #[test]
    fn dmarc_judges_the_policy() {
        assert_eq!(
            dmarc(&rec(&["v=DMARC1; p=reject; rua=mailto:r@x.test"])).verdict,
            Verdict::Pass
        );
        assert_eq!(
            dmarc(&rec(&["v=DMARC1; p=quarantine"])).verdict,
            Verdict::Pass
        );
        assert_eq!(dmarc(&rec(&["v=DMARC1; p=none"])).verdict, Verdict::Warn);
        assert_eq!(dmarc(&rec(&["v=DMARC1"])).verdict, Verdict::Fail);
        assert_eq!(dmarc(&rec(&[])).verdict, Verdict::Fail);
    }

    #[test]
    fn dkim_needs_a_key_at_the_selector() {
        assert_eq!(
            dkim("s1", &rec(&["v=DKIM1; k=rsa; p=MIGfMA0GCSqGSIb3"])).verdict,
            Verdict::Pass
        );
        assert_eq!(
            dkim("s1", &rec(&["v=DKIM1; k=rsa; p="])).verdict,
            Verdict::Fail
        );
        assert_eq!(dkim("s1", &rec(&[])).verdict, Verdict::Fail);
    }

    #[test]
    fn the_score_is_the_mean_of_the_weights() {
        let checks = vec![
            check("a", Verdict::Pass, ""),
            check("b", Verdict::Warn, ""),
            check("c", Verdict::Fail, ""),
            check("d", Verdict::Pass, ""),
        ];
        assert_eq!(score(&checks), 63); // (1 + 0.5 + 0 + 1) / 4 = 62.5, rounded
        assert_eq!(score(&[]), 0);
    }

    #[test]
    fn message_checks_read_the_headers_and_body() {
        let checks = message_checks(Some("example.test"), "Hello", true, true);
        assert_eq!(score(&checks), 100);
        let bad = message_checks(None, "", false, false);
        assert!(bad.iter().all(|c| c.verdict == Verdict::Fail));
    }

    #[test]
    fn the_domain_of_an_address_is_found() {
        assert_eq!(domain_of("Ada <ada@example.test>"), Some("example.test"));
        assert_eq!(domain_of("ada@example.test"), Some("example.test"));
        assert_eq!(domain_of("no address"), None);
    }
}
