//! Captive portal: a campus or hotel Wi-Fi that lets the PC connect but sends every web request to a login page.
//! When the Wi-Fi panel is open on a network without internet, a plain-HTTP probe finds that login page so the panel can
//! offer it under the connected network, the way Windows' own Wi-Fi flyout does.
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

static PORTAL: Mutex<Option<String>> = Mutex::new(None);
static ASK: Mutex<Option<Instant>> = Mutex::new(None);
static START: OnceLock<()> = OnceLock::new();

/// Called while the Wi-Fi panel is painted: `offline` = connected but without internet.
/// Returns the login page found so far; the probe runs on its own thread so drawing never waits on the network.
pub fn update(offline: bool) -> Option<String> {
    if offline {
        *ASK.lock().unwrap() = Some(Instant::now());
    }
    START.get_or_init(|| {
        std::thread::spawn(|| loop {
            // stop probing once the panel has not asked for a few seconds (closed, or the network is fine again)
            let wanted = ASK.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(4));
            let url = if wanted { probe() } else { None };
            {
                let mut cur = PORTAL.lock().unwrap();
                if *cur != url {
                    log_portal(&url);
                    *cur = url;
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        });
    });
    PORTAL.lock().unwrap().clone()
}

/// Keeps a small log of what the probe found (%APPDATA%\WinRust\portal.log): the portal differs by campus, so a wrong
/// or missing link can be told from the log.
fn log_portal(url: &Option<String>) {
    use std::io::Write;
    let Some(dir) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) else { return };
    let path = dir.join(r"WinRust\portal.log");
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&dir));
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{ts} {:?}", url);
    }
}

pub fn current() -> Option<String> {
    PORTAL.lock().unwrap().clone()
}

/// The login page a probe response points at, None when the internet answered directly (204, or Microsoft's own redirect).
fn parse(resp: &str) -> Option<String> {
    let code = resp.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok());
    if let Some(loc) = header_location(resp) {
        return if loc.contains("microsoft.com") { None } else { Some(loc) };
    }
    match code {
        Some(204) => None,
        Some(200) if resp.contains("Microsoft Connect Test") => None,
        Some(200) => Some("http://www.msftconnecttest.com/redirect".into()), // the portal showed its page in place of the probe
        _ => None,
    }
}

/// The Location header of the response head (a portal page's body is not headers).
fn header_location(resp: &str) -> Option<String> {
    let head = resp.split("\r\n\r\n").next().unwrap_or(resp);
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("location") {
                let loc = v.trim().trim_matches('"');
                if (loc.starts_with("http://") || loc.starts_with("https://")) && loc.len() >= 10 && loc.chars().all(|c| c.is_ascii_graphic()) {
                    return Some(loc.to_string());
                }
            }
        }
    }
    None
}

/// One plain HTTP GET; None when the host cannot be reached at all.
fn http_get(host: &str, path: &str) -> Option<String> {
    let addr = (host, 80).to_socket_addrs().ok()?.next()?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: WinRust\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if buf.len() >= 8192 {
                    break;
                }
            }
        }
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Asks plain-HTTP probe addresses the way phones detect a captive portal; a redirect away from the probe or a page in
/// place of its expected answer is the login page.
fn probe() -> Option<String> {
    for (host, path) in [("connectivitycheck.gstatic.com", "/generate_204"), ("www.msftconnecttest.com", "/redirect")] {
        if let Some(resp) = http_get(host, path) {
            return parse(&resp);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn portal_redirect_is_the_login_page() {
        let resp = "HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1:8080/portal/login?wlanuserip=1.2.3.4\r\n\r\n";
        assert_eq!(parse(resp).as_deref(), Some("http://10.0.0.1:8080/portal/login?wlanuserip=1.2.3.4"));
    }

    #[test]
    fn healthy_answers_have_no_portal() {
        assert_eq!(parse("HTTP/1.1 204 No Content\r\n\r\n"), None);
        assert_eq!(parse("HTTP/1.1 302 Moved Temporarily\r\nLocation: http://go.microsoft.com/fwlink/?LinkID=219472\r\n\r\n"), None);
        assert_eq!(parse("HTTP/1.1 200 OK\r\n\r\nMicrosoft Connect Test"), None);
    }
}
