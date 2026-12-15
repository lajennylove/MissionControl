//! TXT lookups from the server itself (MC-T49, round 4): a small DNS client over UDP to the name
//! servers in `/etc/resolv.conf`, so the health report and the mail tester check SPF, DKIM and
//! DMARC without an external service. Only what those checks need is supported: one question
//! (TXT, class IN), the answers' TXT strings, and the response code. A truncated answer is an
//! error (no TCP fallback).

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

const TYPE_TXT: u16 = 16;
const CLASS_IN: u16 = 1;
const TIMEOUT: Duration = Duration::from_secs(3);

/// Why a lookup failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DnsError {
    /// No name server is configured on this server.
    NoServer,
    /// The name is not a valid DNS name.
    BadName,
    /// The server did not answer in time, or the socket failed.
    NoAnswer,
    /// The answer is not a DNS message this client understands, or is for another question.
    Malformed,
    /// The answer was truncated (it needs TCP, which this client does not use).
    Truncated,
    /// The server answered with an error code.
    Refused(u8),
}

impl std::fmt::Display for DnsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoServer => f.write_str("no DNS server is configured on this server"),
            Self::BadName => f.write_str("the name is not a valid DNS name"),
            Self::NoAnswer => f.write_str("the DNS server did not answer"),
            Self::Malformed => f.write_str("the DNS answer could not be read"),
            Self::Truncated => f.write_str("the DNS answer was too long to read"),
            Self::Refused(code) => write!(f, "the DNS server answered with error {code}"),
        }
    }
}

/// The name servers of `/etc/resolv.conf`, in the order written.
pub fn system_nameservers() -> Vec<SocketAddr> {
    std::fs::read_to_string("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.trim().strip_prefix("nameserver"))
        .filter_map(|rest| rest.trim().parse::<std::net::IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .collect()
}

/// The query message for a TXT record of `name`, with an id.
fn query(id: u16, name: &str) -> Result<Vec<u8>, DnsError> {
    let mut out = Vec::with_capacity(32 + name.len());
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&0x0100u16.to_be_bytes()); // recursion desired
    out.extend_from_slice(&1u16.to_be_bytes()); // one question
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // no answers, authority or extra
    let name = name.trim_end_matches('.');
    if name.is_empty() {
        return Err(DnsError::BadName);
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(DnsError::BadName);
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out.extend_from_slice(&TYPE_TXT.to_be_bytes());
    out.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(out)
}

/// Skips a name at `at` (labels or a compression pointer) and returns the offset after it.
fn skip_name(msg: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = *msg.get(at)? as usize;
        if len == 0 {
            return Some(at + 1);
        }
        if len & 0xC0 == 0xC0 {
            return Some(at + 2);
        }
        at += 1 + len;
    }
}

/// The TXT strings of a response to query `id`.
fn read_answer(msg: &[u8], id: u16) -> Result<Vec<String>, DnsError> {
    let u16_at = |at: usize| -> Result<u16, DnsError> {
        msg.get(at..at + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .ok_or(DnsError::Malformed)
    };
    if u16_at(0)? != id {
        return Err(DnsError::Malformed);
    }
    let flags = u16_at(2)?;
    if flags & 0x0200 != 0 {
        return Err(DnsError::Truncated);
    }
    let rcode = (flags & 0x000F) as u8;
    if rcode == 3 {
        return Ok(Vec::new()); // no such name: no records
    }
    if rcode != 0 {
        return Err(DnsError::Refused(rcode));
    }
    let questions = u16_at(4)?;
    let answers = u16_at(6)?;
    let mut at = 12;
    for _ in 0..questions {
        at = skip_name(msg, at).ok_or(DnsError::Malformed)? + 4;
    }
    let mut texts = Vec::new();
    for _ in 0..answers {
        at = skip_name(msg, at).ok_or(DnsError::Malformed)?;
        let rtype = u16_at(at)?;
        let rdlength = u16_at(at + 8)? as usize;
        let data = at + 10;
        let end = data + rdlength;
        if end > msg.len() {
            return Err(DnsError::Malformed);
        }
        if rtype == TYPE_TXT {
            let mut text = String::new();
            let mut p = data;
            while p < end {
                let n = msg[p] as usize;
                let chunk = msg.get(p + 1..p + 1 + n).ok_or(DnsError::Malformed)?;
                text.push_str(&String::from_utf8_lossy(chunk));
                p += 1 + n;
            }
            texts.push(text);
        }
        at = end;
    }
    Ok(texts)
}

/// The TXT records of `name` from `server`.
///
/// # Errors
///
/// See [`DnsError`].
pub fn txt_at(server: SocketAddr, name: &str) -> Result<Vec<String>, DnsError> {
    let id = (std::process::id() as u16) ^ 0x4D43;
    let request = query(id, name)?;
    let bind = if server.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let socket = UdpSocket::bind(bind).map_err(|_| DnsError::NoAnswer)?;
    socket
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|()| socket.set_write_timeout(Some(TIMEOUT)))
        .map_err(|_| DnsError::NoAnswer)?;
    socket.connect(server).map_err(|_| DnsError::NoAnswer)?;
    socket.send(&request).map_err(|_| DnsError::NoAnswer)?;
    let mut buf = [0u8; 4096];
    let n = socket.recv(&mut buf).map_err(|_| DnsError::NoAnswer)?;
    read_answer(&buf[..n], id)
}

/// The TXT records of `name` from the system's name servers, the first that answers.
///
/// # Errors
///
/// No server is configured, or none answered (the last error is returned).
pub fn txt(name: &str) -> Result<Vec<String>, DnsError> {
    let servers = system_nameservers();
    if servers.is_empty() {
        return Err(DnsError::NoServer);
    }
    let mut last = DnsError::NoAnswer;
    for server in servers {
        match txt_at(server, name) {
            Ok(records) => return Ok(records),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::thread;

    /// A fake name server on 127.0.0.1: answers TXT queries from `records` (name -> strings),
    /// with NXDOMAIN for a name it does not hold.
    fn fake_server(records: HashMap<String, Vec<String>>) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        thread::spawn(move || {
            let mut buf = [0u8; 512];
            loop {
                let Ok((n, peer)) = socket.recv_from(&mut buf) else {
                    return;
                };
                let request = &buf[..n];
                let id = [request[0], request[1]];
                // The question's name, as dotted text.
                let mut name = String::new();
                let mut p = 12;
                while request[p] != 0 {
                    let len = request[p] as usize;
                    name.push_str(&String::from_utf8_lossy(&request[p + 1..p + 1 + len]));
                    name.push('.');
                    p += 1 + len;
                }
                let question_end = p + 1 + 4;
                let answers: Vec<Vec<u8>> = records
                    .get(name.trim_end_matches('.'))
                    .into_iter()
                    .flatten()
                    .map(|text| {
                        let mut rr = vec![0xC0, 0x0C, 0, 16, 0, 1, 0, 0, 0, 60];
                        let rdata: Vec<u8> = text
                            .as_bytes()
                            .chunks(255)
                            .flat_map(|c| std::iter::once(c.len() as u8).chain(c.iter().copied()))
                            .collect();
                        rr.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
                        rr.extend(rdata);
                        rr
                    })
                    .collect();
                let rcode: u16 = if answers.is_empty() { 3 } else { 0 };
                let mut reply = Vec::new();
                reply.extend_from_slice(&id);
                reply.extend_from_slice(&(0x8180u16 | rcode).to_be_bytes());
                reply.extend_from_slice(&1u16.to_be_bytes());
                reply.extend_from_slice(&(answers.len() as u16).to_be_bytes());
                reply.extend_from_slice(&[0, 0, 0, 0]);
                reply.extend_from_slice(&request[12..question_end]);
                for rr in answers {
                    reply.extend(rr);
                }
                let _ = socket.send_to(&reply, peer);
            }
        });
        addr
    }

    #[test]
    fn txt_strings_are_read_from_the_answer() {
        let mut records = HashMap::new();
        records.insert(
            "example.test".to_owned(),
            vec!["v=spf1 include:_spf.example.test -all".to_owned()],
        );
        let server = fake_server(records);
        let found = txt_at(server, "example.test").unwrap();
        assert_eq!(found, ["v=spf1 include:_spf.example.test -all"]);
    }

    #[test]
    fn a_missing_name_has_no_records_and_a_bad_name_is_refused() {
        let server = fake_server(HashMap::new());
        assert_eq!(
            txt_at(server, "nothing.example.test").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(query(1, "bad..name"), Err(DnsError::BadName));
    }

    #[test]
    fn a_long_record_is_joined_from_its_strings() {
        let long = "k=rsa; p=".to_owned() + &"A".repeat(400);
        let mut records = HashMap::new();
        records.insert("sel._domainkey.example.test".to_owned(), vec![long.clone()]);
        let server = fake_server(records);
        assert_eq!(
            txt_at(server, "sel._domainkey.example.test").unwrap(),
            [long]
        );
    }
}
