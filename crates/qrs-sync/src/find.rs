//! Finding the other devices: a question sent to everyone on the networks this device is on (a UDP broadcast), and
//! answered straight back by each quickRS listening. An answer says which device it is (its random id) and where to
//! connect; its name only while it's showing a pairing code. The device that asks also connects, so Android, which
//! hears no broadcasts by itself, finds the others by asking.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The port listened on, unless QUICKRS_SYNC_PORT says another (tests).
pub const PORT: u16 = 47_653;

const WHO: &str = "quickRS-sync";

/// A device that answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub addr: SocketAddr,
    /// Its name: it's showing a pairing code.
    pub pairing: Option<String>,
}

/// This device's own addresses on its networks (the home network's kind first).
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut v: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(a) if a.is_private() => Some(a),
            _ => None,
        })
        .collect();
    v.sort_by_key(|a| (a.octets()[0] != 192, *a));
    v.dedup();
    v
}

fn everyone(port: u16) -> Vec<SocketAddr> {
    let mut v = vec![SocketAddr::from((Ipv4Addr::BROADCAST, port))];
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(a) = i.addr
            && !a.ip.is_loopback()
            && let Some(b) = a.broadcast
        {
            v.push(SocketAddr::from((b, port)));
        }
    }
    v.dedup();
    v
}

/// Ask who's there and gather the answers for `wait` (or until `enough` says so). `to`: only this address.
pub fn ask(
    me: &str,
    port: u16,
    to: Option<Ipv4Addr>,
    wait: Duration,
    enough: &dyn Fn(&[Found]) -> bool,
) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let Ok(s) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return out;
    };
    let _ = s.set_broadcast(true);
    let _ = s.set_read_timeout(Some(Duration::from_millis(100)));
    let targets = match to {
        Some(a) => vec![SocketAddr::from((a, port))],
        None => everyone(port),
    };
    let q = json!({"ask": WHO, "id": me}).to_string();
    let start = Instant::now();
    let mut asked = 0;
    let mut buf = [0u8; 1024];
    while start.elapsed() < wait {
        // (asked again after half a second: Wi-Fi drops broadcasts)
        if start.elapsed() >= Duration::from_millis(500) * asked {
            asked += 1;
            for t in &targets {
                let _ = s.send_to(q.as_bytes(), t);
            }
        }
        let Ok((n, from)) = s.recv_from(&mut buf) else {
            continue;
        };
        if let Some(f) = answer_of(&buf[..n], from.ip())
            && f.id != me
            && !out.iter().any(|x| x.id == f.id)
        {
            out.push(f);
            if enough(&out) {
                break;
            }
        }
    }
    out
}

fn answer_of(b: &[u8], from: IpAddr) -> Option<Found> {
    let v: Value = serde_json::from_slice(b).ok()?;
    if v.get("here")?.as_str()? != WHO {
        return None;
    }
    let id = v.get("id")?.as_str()?;
    crate::unhex::<16>(id)?;
    Some(Found {
        id: id.to_string(),
        addr: SocketAddr::new(from, u16::try_from(v.get("port")?.as_u64()?).ok()?),
        pairing: v
            .get("name")
            .and_then(Value::as_str)
            .map(|n| n.chars().filter(|c| !c.is_control()).take(40).collect()),
    })
}

/// The answer to a question that came in (None: not one of ours).
pub fn reply(b: &[u8], me: &str, tcp_port: u16, pairing: Option<&str>) -> Option<String> {
    let v: Value = serde_json::from_slice(b).ok()?;
    if v.get("ask")?.as_str()? != WHO || v.get("id")?.as_str()? == me {
        return None;
    }
    let mut a = json!({"here": WHO, "id": me, "port": tcp_port});
    if let Some(n) = pairing {
        a["name"] = json!(n);
    }
    Some(a.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_answered_and_a_name_only_given_while_pairing() {
        let (a, b) = ("00".repeat(16), "11".repeat(16));
        let q = json!({"ask": WHO, "id": a}).to_string();
        let ip = IpAddr::from([192, 168, 1, 5]);
        let r = reply(q.as_bytes(), &b, 99, None).unwrap();
        let f = answer_of(r.as_bytes(), ip).unwrap();
        assert_eq!(
            (f.id.as_str(), f.addr.port(), &f.pairing),
            (b.as_str(), 99, &None)
        );
        let r = reply(q.as_bytes(), &b, 99, Some("fedora")).unwrap();
        assert_eq!(
            answer_of(r.as_bytes(), ip).unwrap().pairing.as_deref(),
            Some("fedora")
        );
        assert!(reply(q.as_bytes(), &a, 99, None).is_none(), "not its own");
        assert!(reply(b"hello", &b, 99, None).is_none() && answer_of(b"{}", ip).is_none());
    }
}
