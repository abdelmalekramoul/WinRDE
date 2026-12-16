//! Captive portal: a campus or hotel Wi-Fi that lets the PC connect but sends every web request to a login page.
//! When Windows says the adapter is up but has no internet, a small HTTP probe finds that login page so the network
//! list can offer it under the connected network, as Windows' own network flyout does.
use std::{
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{Mutex, OnceLock},
    time::Duration,
};

static PORTAL: Mutex<Option<String>> = Mutex::new(None);
static STARTED: OnceLock<()> = OnceLock::new();

/// The login page of the network the PC is on, None when there is none (online, or not behind a portal).
pub fn current() -> Option<String> {
    PORTAL.lock().unwrap().clone()
}

/// Starts the background check once: every few seconds while an adapter is up without internet, probe for a portal.
pub fn watch() {
    if STARTED.set(()).is_ok() {
        std::thread::spawn(|| {
            // the Network List Manager is COM
            unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
            loop {
                let offline = super::net::adapters().iter().any(|a| a.up && a.internet == Some(false));
                let url = if offline { probe() } else { None };
                *PORTAL.lock().unwrap() = url;
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    }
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

fn header_location(resp: &str) -> Option<String> {
    for line in resp.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("location") {
                let loc = v.trim();
                if loc.starts_with("http://") || loc.starts_with("https://") {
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

/// Asks a plain-HTTP probe address the way phones detect a captive portal; a redirect away from the probe or a page in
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

    #[test]
    fn a_page_in_place_of_the_probe_offers_the_probe_address() {
        assert_eq!(parse("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html>校园网登录</html>").as_deref(), Some("http://www.msftconnecttest.com/redirect"));
    }
}
