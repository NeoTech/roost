//! Is the model server of a session there, and does it have the model? One question by plain
//! HTTP: `GET …/v1/models`, which the usual local servers know. For everything else (https, a
//! different question) there is `needs`.
//!
//! The address can come from an `env_file`, so no message here names it.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::config::Session;
use crate::env::Env;

/// For the whole question.
const LIMIT: Duration = Duration::from_secs(8);
const MOST: usize = 8 << 20;

/// `http://host:port/path`, in its parts.
#[derive(PartialEq)]
pub struct Address {
    /// As it stands in the URL, with the port.
    host: String,
    port: u16,
    path: String,
}

impl Address {
    /// The message does not name the address.
    pub fn read(url: &str) -> Result<Address, String> {
        let Some(rest) = url.strip_prefix("http://") else {
            return Err("roost asks a model server only at an address with http://; for a different one use `needs`".into());
        };
        let bad = "the address of the model server is not right; write it like http://localhost:8000";
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        // Not after the last `:` of an IPv6 address: that one stands in brackets.
        let port = match host.rsplit_once(':').filter(|(_, p)| !p.ends_with(']')) {
            Some((_, p)) => p.parse().map_err(|_| bad)?,
            None => 80,
        };
        let odd = |c: char| c.is_whitespace() || c.is_control() || "@?#".contains(c);
        if host.is_empty() || host.starts_with(':') || rest.contains(odd) {
            return Err(bad.into());
        }
        Ok(Address { host: host.into(), port, path: path.trim_end_matches('/').into() })
    }

    /// The name for the network, without port and brackets.
    fn name(&self) -> &str {
        let name = self.host.strip_suffix(&format!(":{}", self.port)).unwrap_or(&self.host);
        name.trim_start_matches('[').trim_end_matches(']')
    }

    fn list(&self) -> String {
        match self.path.as_str() {
            "" => "/v1/models".into(),
            p if p == "v1" || p.ends_with("/v1") => format!("/{p}/models"),
            p => format!("/{p}/v1/models"),
        }
    }
}

/// What to ask, ready to send.
pub struct Question {
    address: Address,
    model: Option<String>,
    headers: String,
}

/// None: this session has no model server to ask. Err: the settings do not fit.
pub fn question(s: &Session, env: &Env) -> Result<Option<Question>, String> {
    let Some(server) = &s.server else { return Ok(None) };
    let of_agent = env.get("ANTHROPIC_BASE_URL").map(Address::read);
    let address = match (&server.url, of_agent.as_ref()) {
        (Some(u), _) => Address::read(u)?,
        (None, Some(Ok(_))) => Address::read(env.get("ANTHROPIC_BASE_URL").unwrap_or_default())?,
        (None, Some(Err(e))) => return Err(format!("ANTHROPIC_BASE_URL: {e}")),
        (None, None) => return Err("its `server` has no `url`, and it has no ANTHROPIC_BASE_URL".into()),
    };
    let mut headers = String::new();
    // The key goes only to the server for which it is.
    if of_agent.is_some_and(|a| a.is_ok_and(|a| a.host == address.host && a.port == address.port)) {
        for (header, name) in [("Authorization: Bearer ", "ANTHROPIC_AUTH_TOKEN"), ("x-api-key: ", "ANTHROPIC_API_KEY")] {
            if let Some(key) = env.get(name).filter(|k| !k.contains(char::is_control)) {
                headers += &format!("{header}{key}\r\n");
            }
        }
    }
    Ok(Some(Question { address, model: server.model.clone(), headers }))
}

/// Err: why a session cannot work with it now.
pub fn ask(q: &Question) -> Result<(), String> {
    let answer = talk(q).ok_or("it does not answer")?;
    let (head, body) = answer.split_once("\r\n\r\n").ok_or("it does not answer in HTTP")?;
    let code = head.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).filter(|_| head.starts_with("HTTP/"));
    match code {
        Some(200) => {}
        Some(401 | 403) => return Err("it refuses the key".into()),
        Some(c) => return Err(format!("it answers with the status {c}")),
        None => return Err("it does not answer in HTTP".into()),
    }
    let Some(model) = &q.model else { return Ok(()) };
    let list: serde_json::Value = serde_json::from_str(body).map_err(|_| "it gives no list of its models")?;
    let list = list.get("data").and_then(|d| d.as_array()).ok_or("it gives no list of its models")?;
    if list.iter().any(|m| m.get("id").and_then(|i| i.as_str()) == Some(model)) {
        Ok(())
    } else {
        Err(format!("it does not have the model {model}"))
    }
}

fn talk(q: &Question) -> Option<String> {
    let end = Instant::now() + LIMIT;
    let left = || end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero());
    let places = (q.address.name(), q.address.port).to_socket_addrs().ok()?;
    let mut stream = places.into_iter().find_map(|p| TcpStream::connect_timeout(&p, left()?.min(LIMIT / 2)).ok())?;
    stream.set_write_timeout(left()).ok()?;
    // HTTP/1.0: the server closes after the answer and does not send it in chunks.
    let text = format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nAccept: application/json\r\n{}Connection: close\r\n\r\n",
        q.address.list(),
        q.address.host,
        q.headers
    );
    stream.write_all(text.as_bytes()).ok()?;
    let mut all = Vec::new();
    let mut part = [0; 8192];
    loop {
        stream.set_read_timeout(Some(left()?)).ok()?;
        match stream.read(&mut part).ok()? {
            0 => return Some(String::from_utf8_lossy(&all).into_owned()),
            n => all.extend_from_slice(part.get(..n)?),
        }
        if all.len() > MOST {
            return None;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let f = |u: &str| Address::read(u).map(|a| (a.name().to_string(), a.port, a.list())).ok();
        let all = |n: &str, p, l: &str| Some((n.to_string(), p, l.to_string()));
        assert_eq!(f("http://localhost"), all("localhost", 80, "/v1/models"));
        assert_eq!(f("http://a:8000/"), all("a", 8000, "/v1/models"));
        assert_eq!(f("http://[::1]:8000/v1"), all("::1", 8000, "/v1/models"));
        assert_eq!(f("http://[::1]"), all("::1", 80, "/v1/models"));
        assert_eq!(f("http://a/x/"), all("a", 80, "/x/v1/models"));
        for bad in ["https://a", "a:8000", "http://", "http://:80", "http://a:x", "http://u:p@a", "http://a/x y"] {
            assert!(f(bad).is_none(), "{bad}");
        }
    }
}
