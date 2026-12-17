//! Local HTTP/1.1 LAN QR file transfer server (staged uploads with PC-side confirmation).
use std::{
    env,
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicUsize, Ordering::Relaxed}},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::HWND,
    NetworkManagement::IpHelper::{GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH},
    Networking::WinSock::{AF_INET, SOCKADDR_IN},
    UI::WindowsAndMessaging::{IsWindow, PostMessageW, WM_APP},
};
use winrust_common::t;
use crate::{jobs, qr_code, share_qr::{NicEndpoint, PendingSummary, SharePayload, TransferHost, WM_QR_PENDING}};

const MAX_FILES: usize = 500;
const MAX_PENDING: usize = 50;
const MAX_CONNS: usize = 16;
const STREAM_BUF: usize = 256 * 1024;
const IF_OPER_STATUS_UP: i32 = 1;
const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_WIFI: u32 = 71;

static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(1);

#[link(name = "advapi32")]
unsafe extern "system" {
    fn SystemFunction036(buf: *mut u8, len: u32) -> u8;
}

#[derive(Clone, Debug)]
struct SharedFile {
    index: usize,
    name: String,
    rel_name: String,
    full_path: PathBuf,
    size: u64,
    size_text: String,
    is_media: bool,
    uploaded: bool,
}

#[derive(Clone, Debug)]
struct PendingUpload {
    id: u64,
    name: String,
    size: u64,
    size_text: String,
    staged_path: PathBuf,
}

#[derive(Clone, Debug)]
struct UploadReceipt {
    id: u64,
    name: String,
    size: String,
    state: &'static str, // "pending" | "saved" | "rejected"
}

struct ShareSession {
    token: String,
    title: String,
    summary: String,
    save_dir: PathBuf,
    stage_dir: PathBuf,
    owner_hwnd: isize,
    qr_hwnd: AtomicIsize,
    port: u16,
    stop: AtomicBool,
    active_conns: AtomicUsize,
    items: Mutex<Vec<SharedFile>>,
    pending: Mutex<Vec<PendingUpload>>,
    receipts: Mutex<Vec<UploadReceipt>>,
}

impl ShareSession {
    fn notify_qr(&self) {
        let qh = self.qr_hwnd.load(Relaxed);
        if qh != 0 && unsafe { IsWindow(qh as HWND) != 0 } {
            unsafe { PostMessageW(qh as HWND, WM_QR_PENDING, 0, 0) };
        }
    }
    fn set_receipt(&self, id: u64, state: &'static str) {
        let mut r = self.receipts.lock().unwrap();
        if let Some(item) = r.iter_mut().find(|x| x.id == id) { item.state = state; }
    }
}

impl TransferHost for ShareSession {
    fn attach_qr_window(&self, hwnd: isize) { self.qr_hwnd.store(hwnd, Relaxed); }

    fn pending_summary(&self) -> Option<PendingSummary> {
        let p = self.pending.lock().unwrap();
        if p.is_empty() { return None; }
        let total: u64 = p.iter().map(|x| x.size).sum();
        let headline = if p.len() == 1 {
            p[0].name.clone()
        } else {
            format!("{} (+{})", p[0].name, p.len() - 1)
        };
        Some(PendingSummary { count: p.len(), headline, total_size: format_bytes(total) })
    }

    fn accept_pending(&self) -> Result<usize, String> {
        let batch: Vec<PendingUpload> = {
            let mut p = self.pending.lock().unwrap();
            std::mem::take(&mut *p)
        };
        if batch.is_empty() { return Ok(0); }
        let mut saved = 0usize;
        let mut first_err: Option<String> = None;
        let mut retry_back = Vec::new();
        for up in batch {
            let dest = jobs::free_name(&self.save_dir, &up.name, false);
            match move_across_volumes(&up.staged_path, &dest) {
                Ok(()) => {
                    let final_name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(up.name);
                    let mut items = self.items.lock().unwrap();
                    let idx = items.len();
                    items.push(SharedFile {
                        index: idx, is_media: is_media(&final_name), size_text: up.size_text,
                        uploaded: true, rel_name: final_name.clone(), name: final_name,
                        full_path: dest, size: up.size,
                    });
                    self.set_receipt(up.id, "saved");
                    saved += 1;
                }
                Err(e) => {
                    if first_err.is_none() { first_err = Some(e.to_string()); }
                    retry_back.push(up);
                }
            }
        }
        if !retry_back.is_empty() {
            let mut p = self.pending.lock().unwrap();
            retry_back.append(&mut *p);
            *p = retry_back;
        }
        if saved > 0 && self.owner_hwnd != 0 && unsafe { IsWindow(self.owner_hwnd as HWND) != 0 } {
            unsafe { PostMessageW(self.owner_hwnd as HWND, WM_APP, 0, 0) };
        }
        if let Some(err) = first_err {
            if saved == 0 { return Err(err); }
        }
        Ok(saved)
    }

    fn reject_pending(&self) {
        let batch: Vec<PendingUpload> = {
            let mut p = self.pending.lock().unwrap();
            std::mem::take(&mut *p)
        };
        for up in batch {
            let _ = fs::remove_file(&up.staged_path);
            self.set_receipt(up.id, "rejected");
        }
    }

    fn shutdown(&self) {
        if self.stop.swap(true, Relaxed) { return; }
        self.reject_pending();
        let _ = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], self.port)), Duration::from_millis(200));
        let _ = fs::remove_dir_all(&self.stage_dir);
    }
}

pub struct RunningShare {
    pub payload: SharePayload,
    host: Arc<ShareSession>,
}

impl RunningShare {
    pub fn into_parts(self) -> (SharePayload, Arc<dyn TransferHost>) {
        (self.payload, self.host)
    }
}

/// Starts a bidirectional LAN QR session; uploads are staged in `%TEMP%` until confirmed on the PC.
pub fn start(paths: &[PathBuf], save_dir: PathBuf, owner_hwnd: isize) -> Result<RunningShare, String> {
    if !save_dir.is_dir() {
        return Err(t!("Целевая папка не найдена", "Target folder does not exist", ja: "保存先フォルダーが見つかりません", pt: "Pasta de destino não existe", zh: "目标文件夹不存在", es: "La carpeta de destino no existe", de: "Zielordner existiert nicht", fr: "Le dossier de destination n’existe pas", tr: "Hedef klasör bulunamadı", tw: "目標資料夾不存在", ko: "대상 폴더가 존재하지 않습니다").into());
    }
    let items = collect_files(paths);
    let save_dir_name = save_dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| save_dir.to_string_lossy().into_owned());

    let badge = t!("QR-обмен по LAN", "LAN QR", ja: "LAN QR", pt: "QR LAN", zh: "局域网互传", es: "QR LAN", de: "LAN-QR", fr: "QR LAN", tr: "LAN QR", tw: "區域網路互傳", ko: "LAN QR").to_string();
    let (title, summary) = if items.is_empty() {
        (save_dir_name, save_dir.to_string_lossy().into_owned())
    } else {
        let total: u64 = items.iter().map(|it| it.size).sum();
        let title = if items.len() == 1 { items[0].name.clone() } else { format!("{} (+{})", items[0].name, items.len() - 1) };
        let sz = if items.len() == 1 { format_bytes(total) } else { format!("{} · {}", items.len(), format_bytes(total)) };
        (title, sz)
    };

    let listener = TcpListener::bind(("0.0.0.0", 0)).map_err(|e| format!("bind failed: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let token = random_token();
    let stage_dir = env::temp_dir().join(format!("winrust-lan-{}-{token}", std::process::id()));
    fs::create_dir_all(&stage_dir).map_err(|e| format!("staging dir failed: {e}"))?;

    let mut raw_nics = discover_lan_nics();
    if raw_nics.is_empty() { raw_nics.push(("127.0.0.1".into(), "127.0.0.1 (Local)".into())); }
    let mut nics = Vec::with_capacity(raw_nics.len());
    for (ip, label) in raw_nics {
        let url = format!("http://{ip}:{port}/s/{token}");
        let (qr_size, qr_bits) = qr_code::encode(&url).ok_or_else(|| "QR encoding failed".to_string())?;
        nics.push(NicEndpoint { label, url, qr_size, qr_bits });
    }

    let session = Arc::new(ShareSession {
        token, title: title.clone(), summary: summary.clone(), save_dir, stage_dir,
        owner_hwnd, qr_hwnd: AtomicIsize::new(0), port,
        stop: AtomicBool::new(false), active_conns: AtomicUsize::new(0),
        items: Mutex::new(items), pending: Mutex::new(Vec::new()), receipts: Mutex::new(Vec::new()),
    });
    let sess_bg = Arc::clone(&session);
    let _ = std::thread::Builder::new().name("rx-lan-share".into()).spawn(move || {
        for conn in listener.incoming() {
            if sess_bg.stop.load(Relaxed) { break; }
            let Ok(mut stream) = conn else { continue };
            if sess_bg.active_conns.fetch_add(1, Relaxed) >= MAX_CONNS {
                sess_bg.active_conns.fetch_sub(1, Relaxed);
                let _ = write_simple(&mut stream, "503 Service Unavailable", "text/plain", b"Busy", false);
                continue;
            }
            let s = Arc::clone(&sess_bg);
            std::thread::spawn(move || {
                handle_client(stream, &s);
                s.active_conns.fetch_sub(1, Relaxed);
            });
        }
    });

    Ok(RunningShare { payload: SharePayload { badge, title, summary, nics }, host: session })
}

// ---------- Helpers: Cross-Volume Move, CSPRNG, Sanitization, NICs ----------

fn move_across_volumes(src: &Path, dst: &Path) -> std::io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            if let Err(e) = fs::copy(src, dst) {
                let _ = fs::remove_file(dst);
                return Err(e);
            }
            let _ = fs::remove_file(src);
            Ok(())
        }
    }
}

fn random_token() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut raw = [0u8; 12];
    let ok = unsafe { SystemFunction036(raw.as_mut_ptr(), raw.len() as u32) != 0 };
    if !ok {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0u128, |d| d.as_nanos()) as u64;
        for (i, b) in raw.iter_mut().enumerate() { *b = (t.rotate_left((i * 7) as u32) ^ (std::process::id() as u64)) as u8; }
    }
    raw.iter().map(|&b| ALPHABET[(b as usize) % ALPHABET.len()] as char).collect()
}

fn is_media(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".gif", ".webp", ".svg", ".mp4", ".mov", ".webm", ".mp3", ".wav", ".pdf", ".txt"]
        .iter().any(|ext| low.ends_with(ext))
}

fn format_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if b < 1024 { return format!("{b} B"); }
    let (mut v, mut i) = (b as f64, 0usize);
    while v >= 1024.0 && i + 1 < U.len() { v /= 1024.0; i += 1; }
    format!("{v:.2} {}", U[i])
}

fn collect_files(paths: &[PathBuf]) -> Vec<SharedFile> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<SharedFile>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut ents: Vec<_> = rd.flatten().collect();
        ents.sort_by_key(|e| e.file_name());
        for ent in ents {
            if out.len() >= MAX_FILES { break; }
            let full = ent.path();
            let name = ent.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if let Ok(md) = ent.metadata() {
                if md.is_dir() { walk(&full, &rel, out); }
                else if md.is_file() {
                    let size = md.len();
                    out.push(SharedFile { index: out.len(), is_media: is_media(&name), size_text: format_bytes(size), uploaded: false, name, rel_name: rel, full_path: full, size });
                }
            }
        }
    }
    let mut out = Vec::new();
    for p in paths {
        if out.len() >= MAX_FILES { break; }
        let Ok(md) = fs::metadata(p) else { continue };
        if md.is_file() {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            let size = md.len();
            out.push(SharedFile { index: out.len(), is_media: is_media(&name), size_text: format_bytes(size), uploaded: false, rel_name: name.clone(), name, full_path: p.clone(), size });
        } else if md.is_dir() {
            let root = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            walk(p, &root, &mut out);
        }
    }
    out
}

pub fn percent_decode_utf8(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hx = |b: u8| match b { b'0'..=b'9' => Some(b - b'0'), b'a'..=b'f' => Some(b - b'a' + 10), b'A'..=b'F' => Some(b - b'A' + 10), _ => None };
            if let (Some(h), Some(l)) = (hx(bytes[i + 1]), hx(bytes[i + 2])) { out.push((h << 4) | l); i += 3; continue; }
        } else if bytes[i] == b'+' {
            out.push(b' '); i += 1; continue;
        }
        out.push(bytes[i]); i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    matches!(stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
        | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
        | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

pub fn sanitize_upload_name(raw: &str) -> Option<String> {
    let decoded = percent_decode_utf8(raw);
    let base = decoded.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base.chars().filter(|&c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let cleaned = cleaned.trim().trim_end_matches('.');
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." { return None; }
    if is_windows_reserved_name(cleaned) { return Some(format!("_{cleaned}")); }
    Some(cleaned.to_string())
}

fn is_ignored_adapter(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    ["wsl", "vethernet", "vmnet", "virtual", "vmware", "vbox", "docker", "loopback",
     "bluetooth", "hyper-v", "tailscale", "zerotier", "wintun", "meta", "clash", "mihomo", "sing-box", "tap", "tun"]
        .iter().any(|k| low.contains(k))
}

fn is_usable_lan_ip(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !ip.is_loopback() && !ip.is_unspecified() && !(a == 169 && b == 254) && !(a == 198 && (b == 18 || b == 19))
}

fn score_nic(ip: Ipv4Addr, if_type: u32, name: &str) -> (u8, String) {
    let [a, b, c, _] = ip.octets();
    let low = name.to_ascii_lowercase();
    if a == 192 && b == 168 && c == 43 { return (100, format!("{ip} (Hotspot)")); }
    if a == 172 && b == 20 && c == 10 { return (100, format!("{ip} (Hotspot)")); }
    if a == 192 && b == 168 && c == 137 { return (90, format!("{ip} (Hotspot)")); }
    if if_type == IF_TYPE_WIFI || low.contains("wlan") || low.contains("wi-fi") || low.contains("wifi") || name.contains("无线") {
        return (80, format!("{ip} (WLAN)"));
    }
    if if_type == IF_TYPE_ETHERNET { return (50, format!("{ip} ({name})")); }
    (20, format!("{ip} ({name})"))
}

fn discover_lan_nics() -> Vec<(String, String)> {
    let mut found: Vec<(u8, String, String)> = Vec::new();
    unsafe {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut sz = 16 * 1024u32;
        let mut buf = vec![0u8; sz as usize];
        let mut r = GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null_mut(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut sz);
        if r == 111 {
            buf.resize(sz as usize, 0);
            r = GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null_mut(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut sz);
        }
        if r == 0 {
            let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while !cur.is_null() {
                let ad = &*cur;
                if ad.OperStatus == IF_OPER_STATUS_UP {
                    let (friendly, desc) = (read_pwstr(ad.FriendlyName), read_pwstr(ad.Description));
                    if !is_ignored_adapter(&friendly) && !is_ignored_adapter(&desc) {
                        let mut ua = ad.FirstUnicastAddress;
                        while !ua.is_null() {
                            let sa = (*ua).Address.lpSockaddr;
                            if !sa.is_null() && (*sa).sa_family == AF_INET {
                                let sin = &*(sa as *const SOCKADDR_IN);
                                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                                if is_usable_lan_ip(ip) {
                                    let ip_s = ip.to_string();
                                    if !found.iter().any(|(_, e, _)| e == &ip_s) {
                                        let (p, lbl) = score_nic(ip, ad.IfType, &friendly);
                                        found.push((p, ip_s, lbl));
                                    }
                                }
                            }
                            ua = (*ua).Next;
                        }
                    }
                }
                cur = ad.Next;
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    if !found.is_empty() { return found.into_iter().map(|(_, ip, lbl)| (ip, lbl)).collect(); }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                if is_usable_lan_ip(*v4.ip()) { let s = v4.ip().to_string(); return vec![(s.clone(), format!("{s} (LAN)"))]; }
            }
        }
    }
    Vec::new()
}

unsafe fn read_pwstr(p: *const u16) -> String {
    if p.is_null() { return String::new(); }
    let mut n = 0usize;
    while unsafe { *p.add(n) } != 0 { n += 1; }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n) })
}

// ---------- HTTP/1.1 Bidirectional Server ----------

fn handle_client(mut stream: TcpStream, sess: &ShareSession) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nodelay(true);
    let mut head_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let body_start = loop {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                head_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = head_buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos + 4; }
                if head_buf.len() > 32768 { return; }
            }
        }
    };
    let req_txt = String::from_utf8_lossy(&head_buf[..body_start]);
    let mut lines = req_txt.lines();
    let Some(first) = lines.next() else { return };
    let mut parts = first.split_whitespace();
    let (Some(method), Some(raw_target)) = (parts.next(), parts.next()) else { return };

    let (mut range_hdr, mut content_len, mut expect_100) = (None, None, false);
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim(), v.trim());
            if k.eq_ignore_ascii_case("range") { range_hdr = Some(v.to_string()); }
            else if k.eq_ignore_ascii_case("content-length") { content_len = v.parse::<u64>().ok(); }
            else if k.eq_ignore_ascii_case("expect") && v.eq_ignore_ascii_case("100-continue") { expect_100 = true; }
        }
    }

    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));
    let root = format!("/s/{}", sess.token);

    if (method == "PUT" || method == "POST") && path == format!("{root}/upload") {
        let raw_name = query.split('&').find_map(|kv| kv.strip_prefix("name=")).unwrap_or("upload.bin");
        let Some(clean_name) = sanitize_upload_name(raw_name) else {
            let _ = write_simple(&mut stream, "400 Bad Request", "application/json", br#"{"ok":false,"error":"bad name"}"#, false);
            return;
        };
        let Some(total_len) = content_len else {
            let _ = write_simple(&mut stream, "411 Length Required", "application/json", br#"{"ok":false,"error":"no length"}"#, false);
            return;
        };
        if sess.pending.lock().unwrap().len() >= MAX_PENDING {
            let _ = write_simple(&mut stream, "429 Too Many Requests", "application/json", br#"{"ok":false,"error":"queue full"}"#, false);
            return;
        }
        if expect_100 { let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n"); }
        handle_upload(&mut stream, sess, &clean_name, total_len, &head_buf[body_start..]);
        return;
    }

    if method != "GET" && method != "HEAD" {
        let _ = write_simple(&mut stream, "405 Method Not Allowed", "text/plain", b"Method Not Allowed", false);
        return;
    }
    let head_only = method == "HEAD";
    if path == root || path == format!("{root}/") {
        let html = render_page(sess);
        let _ = write_simple(&mut stream, "200 OK", "text/html; charset=utf-8", html.as_bytes(), head_only);
        return;
    }
    if path == format!("{root}/state") {
        let json = render_state_json(sess);
        let _ = write_simple(&mut stream, "200 OK", "application/json; charset=utf-8", json.as_bytes(), head_only);
        return;
    }
    if let Some(rest) = path.strip_prefix(&format!("{root}/file/")) {
        if let Ok(idx) = rest.parse::<usize>() {
            if let Some(item) = sess.items.lock().unwrap().get(idx).cloned() {
                let inline = query.split('&').any(|kv| kv == "inline=1");
                let _ = serve_file_range(&mut stream, &item, range_hdr.as_deref(), inline, head_only, &sess.stop);
                return;
            }
        }
    }
    let _ = write_simple(&mut stream, "404 Not Found", "text/plain", b"Not Found", head_only);
}

fn handle_upload(stream: &mut TcpStream, sess: &ShareSession, clean_name: &str, total_len: u64, initial_body: &[u8]) {
    let id = UPLOAD_SEQ.fetch_add(1, Relaxed);
    let staged_path = sess.stage_dir.join(format!("up-{id}.part"));
    let mut file = match File::create(&staged_path) {
        Ok(f) => f,
        Err(e) => {
            let msg = format!(r#"{{"ok":false,"error":"{}"}}"#, escape_json(&e.to_string()));
            let _ = write_simple(stream, "500 Internal Server Error", "application/json", msg.as_bytes(), false);
            return;
        }
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let (mut written, mut failed) = (0u64, false);
    if !initial_body.is_empty() {
        let take = (initial_body.len() as u64).min(total_len) as usize;
        if file.write_all(&initial_body[..take]).is_err() { failed = true; } else { written += take as u64; }
    }
    let mut buf = vec![0u8; STREAM_BUF];
    while !failed && written < total_len && !sess.stop.load(Relaxed) {
        let want = ((total_len - written) as usize).min(buf.len());
        match stream.read(&mut buf[..want]) {
            Ok(0) | Err(_) => { failed = true; break; }
            Ok(n) => {
                if file.write_all(&buf[..n]).is_err() { failed = true; break; }
                written += n as u64;
            }
        }
    }
    let _ = file.flush();
    drop(file);

    if failed || written != total_len || sess.stop.load(Relaxed) {
        let _ = fs::remove_file(&staged_path);
        let _ = write_simple(stream, "499 Client Closed Request", "application/json", br#"{"ok":false}"#, false);
        return;
    }

    let size_text = format_bytes(total_len);
    {
        let mut pend = sess.pending.lock().unwrap();
        if sess.stop.load(Relaxed) || pend.len() >= MAX_PENDING {
            drop(pend);
            let _ = fs::remove_file(&staged_path);
            let _ = write_simple(stream, "429 Too Many Requests", "application/json", br#"{"ok":false}"#, false);
            return;
        }
        pend.push(PendingUpload {
            id, name: clean_name.to_string(), size: total_len, size_text: size_text.clone(), staged_path,
        });
    }
    sess.receipts.lock().unwrap().push(UploadReceipt {
        id, name: clean_name.to_string(), size: size_text, state: "pending",
    });
    sess.notify_qr();

    let resp = format!(r#"{{"ok":true,"id":{id},"state":"pending"}}"#);
    let _ = write_simple(stream, "200 OK", "application/json; charset=utf-8", resp.as_bytes(), false);
}

fn write_simple(stream: &mut TcpStream, status: &str, ct: &str, body: &[u8], head_only: bool) -> std::io::Result<()> {
    let hdr = format!("HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(hdr.as_bytes())?;
    if !head_only { stream.write_all(body)?; }
    Ok(())
}

pub fn parse_range(hdr: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 { return None; }
    let (s, e) = hdr.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (s, e) = (s.trim(), e.trim());
    if !s.is_empty() {
        let start = s.parse::<u64>().ok()?;
        let end = if e.is_empty() { total - 1 } else { e.parse::<u64>().ok()?.min(total - 1) };
        (start <= end && start < total).then_some((start, end))
    } else if !e.is_empty() {
        let suf = e.parse::<u64>().ok()?;
        (suf > 0).then_some((total.saturating_sub(suf), total - 1))
    } else { None }
}

fn percent_encode_utf8(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { out.push(b as char); }
        else { out.push_str(&format!("%{b:02X}")); }
    }
    out
}

fn guess_mime(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg", "png" => "image/png", "gif" => "image/gif", "webp" => "image/webp",
        "svg" => "image/svg+xml", "mp4" => "video/mp4", "mov" => "video/quicktime", "webm" => "video/webm",
        "mp3" => "audio/mpeg", "wav" => "audio/wav", "pdf" => "application/pdf", "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn serve_file_range(stream: &mut TcpStream, item: &SharedFile, range_hdr: Option<&str>, inline: bool, head_only: bool, stop: &AtomicBool) -> std::io::Result<()> {
    let mut f = File::open(&item.full_path)?;
    let total = f.metadata()?.len();
    let (status, start, end) = match range_hdr {
        Some(h) => match parse_range(h, total) {
            Some((s, e)) => ("206 Partial Content", s, e),
            None => return stream.write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()),
        },
        None => ("200 OK", 0, total.saturating_sub(1)),
    };
    let len = if total == 0 { 0 } else { end - start + 1 };
    let disp = if inline { "inline" } else { "attachment" };
    let ct = if inline { guess_mime(&item.name) } else { "application/octet-stream" };
    let mut hdr = format!(
        "HTTP/1.1 {status}\r\nAccept-Ranges: bytes\r\nContent-Type: {ct}\r\nContent-Disposition: {disp}; filename*=UTF-8''{}\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        percent_encode_utf8(&item.name)
    );
    if status.starts_with("206") { hdr.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n")); }
    hdr.push_str("\r\n");
    stream.write_all(hdr.as_bytes())?;
    if head_only || len == 0 { return Ok(()); }
    f.seek(SeekFrom::Start(start))?;
    let (mut rem, mut buf) = (len, vec![0u8; STREAM_BUF]);
    while rem > 0 && !stop.load(Relaxed) {
        let want = (rem as usize).min(buf.len());
        let n = f.read(&mut buf[..want])?;
        if n == 0 { break; }
        stream.write_all(&buf[..n])?;
        rem -= n as u64;
    }
    Ok(())
}

fn escape_html(s: &str) -> String {
    s.chars().fold(String::with_capacity(s.len()), |mut o, c| {
        match c { '&' => o.push_str("&amp;"), '<' => o.push_str("&lt;"), '>' => o.push_str("&gt;"), '"' => o.push_str("&quot;"), '\'' => o.push_str("&#39;"), _ => o.push(c) }
        o
    })
}

fn escape_json(s: &str) -> String {
    s.chars().fold(String::with_capacity(s.len()), |mut o, c| {
        match c { '"' => o.push_str("\\\""), '\\' => o.push_str("\\\\"), '<' => o.push_str("\\u003c"), '\n' => o.push_str("\\n"), '\r' => o.push_str("\\r"), '\t' => o.push_str("\\t"), c if c.is_control() => o.push(' '), c => o.push(c) }
        o
    })
}

fn render_state_json(sess: &ShareSession) -> String {
    let items = sess.items.lock().unwrap();
    let recs = sess.receipts.lock().unwrap();
    let mut out = String::from(r#"{"files":["#);
    for (i, it) in items.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push_str(&format!(r#"{{"index":{},"name":"{}","rel":"{}","size":"{}","media":{},"up":{}}}"#, it.index, escape_json(&it.name), escape_json(&it.rel_name), escape_json(&it.size_text), it.is_media, it.uploaded));
    }
    out.push_str(r#"],"receipts":["#);
    for (i, r) in recs.iter().enumerate() {
        if i > 0 { out.push(','); }
        out.push_str(&format!(r#"{{"id":{},"name":"{}","size":"{}","state":"{}"}}"#, r.id, escape_json(&r.name), escape_json(&r.size), r.state));
    }
    out.push_str("]}");
    out
}

fn render_page(sess: &ShareSession) -> String {
    let t_upload = t!("Отправить", "Upload", ja: "アップロード", pt: "Enviar", zh: "上传", es: "Subir", de: "Hochladen", fr: "Envoyer", tr: "Yükle", tw: "上傳", ko: "업로드");
    let t_drop = t!("Выбрать или перетащить файлы", "Choose or drop files", ja: "ファイルを選択またはドロップ", pt: "Escolher ou arrastar arquivos", zh: "选择或拖拽文件", es: "Elegir o soltar archivos", de: "Dateien wählen oder ablegen", fr: "Choisir ou déposer des fichiers", tr: "Dosya seç veya bırak", tw: "選擇或拖曳檔案", ko: "파일 선택 또는 드래그");
    let t_files = t!("Файлы", "Files", ja: "ファイル", pt: "Arquivos", zh: "文件", es: "Archivos", de: "Dateien", fr: "Fichiers", tr: "Dosyalar", tw: "檔案", ko: "파일");
    let t_dl_all = t!("Скачать все", "Download all", ja: "すべて保存", pt: "Baixar tudo", zh: "全部下载", es: "Descargar todo", de: "Alle laden", fr: "Tout télécharger", tr: "Tümünü indir", tw: "全部下載", ko: "모두 다운로드");
    let t_dl = t!("Скачать", "Download", ja: "保存", pt: "Baixar", zh: "下载", es: "Descargar", de: "Laden", fr: "Télécharger", tr: "İndir", tw: "下載", ko: "다운로드");
    let t_pre = t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "预览", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "預覽", ko: "열기");
    let t_empty = t!("Нет файлов", "No files", ja: "ファイルなし", pt: "Sem arquivos", zh: "暂无文件", es: "Sin archivos", de: "Keine Dateien", fr: "Aucun fichier", tr: "Dosya yok", tw: "尚無檔案", ko: "파일 없음");
    let t_wait = t!("Ожидание", "Pending", ja: "確認待ち", pt: "Pendente", zh: "待确认", es: "Pendiente", de: "Ausstehend", fr: "En attente", tr: "Bekliyor", tw: "待確認", ko: "대기 중");
    let t_saved = t!("Сохранено", "Saved", ja: "保存済み", pt: "Salvo", zh: "已保存", es: "Guardado", de: "Gespeichert", fr: "Enregistré", tr: "Kaydedildi", tw: "已儲存", ko: "저장됨");
    let t_rej = t!("Отклонено", "Rejected", ja: "拒否", pt: "Recusado", zh: "已拒绝", es: "Rechazado", de: "Abgelehnt", fr: "Refusé", tr: "Reddedildi", tw: "已拒絕", ko: "거절됨");

    let (title, summary, init_json) = (escape_html(&sess.title), escape_html(&sess.summary), render_state_json(sess));
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} - WinRust</title><style>
:root{{color-scheme:dark light;--bg:#0f1115;--card:#181b22;--c2:#1f232d;--ln:#2a2f3a;--fg:#f3f5f8;--mu:#9aa3b2;--ac:#0a84ff;--ok:#28af60;--wn:#e09f24;--er:#e84057}}
@media(prefers-color-scheme:light){{:root{{--bg:#f4f6fa;--card:#fff;--c2:#f7f9fc;--ln:#e3e7ef;--fg:#181c24;--mu:#5e6778}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100vh;font-family:system-ui,-apple-system,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;background:var(--bg);color:var(--fg);display:flex;align-items:center;justify-content:center;padding:16px}}
.card{{width:100%;max-width:540px;background:var(--card);border:1px solid var(--ln);border-radius:20px;padding:22px;box-shadow:0 16px 40px rgba(0,0,0,.28)}}
h1{{margin:0 0 4px;font-size:18px;word-break:break-all}}.sub{{color:var(--mu);font-size:13px;margin-bottom:14px;word-break:break-all}}
.sec{{margin-top:16px}}.sh{{display:flex;align-items:center;justify-content:space-between;margin-bottom:10px;font-size:13px;font-weight:600;color:var(--mu)}}
.drop{{border:1.5px dashed var(--ln);background:var(--c2);border-radius:14px;padding:18px 14px;text-align:center;cursor:pointer}}
.drop.over{{border-color:var(--ac);background:rgba(10,132,255,.1)}}.dt{{font-size:14px;font-weight:600}}
.q{{display:flex;flex-direction:column;gap:8px;margin-top:10px}}.qr{{padding:10px 12px;border-radius:12px;background:var(--c2);border:1px solid var(--ln);font-size:13px}}
.qt{{display:flex;justify-content:space-between;gap:8px;margin-bottom:6px}}.qn{{font-weight:600;word-break:break-all}}.qs{{color:var(--mu);white-space:nowrap}}
.bar{{height:6px;background:rgba(128,128,128,.2);border-radius:999px;overflow:hidden}}.fl{{height:100%;width:0%;background:var(--ac);transition:width .12s}}
.fl.ok{{background:var(--ok)}}.fl.wn{{background:var(--wn)}}.fl.er{{background:var(--er)}}
.list{{display:flex;flex-direction:column;gap:9px;max-height:46vh;overflow:auto}}
.row{{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:11px 13px;border:1px solid var(--ln);border-radius:12px}}
.meta{{min-width:0;flex:1}}.name{{font-size:14px;font-weight:600;word-break:break-all}}.size{{font-size:12px;color:var(--mu);margin-top:2px}}
.ops{{display:flex;gap:7px;flex-shrink:0}}.btn{{display:inline-flex;align-items:center;padding:7px 13px;border-radius:10px;font-size:13px;font-weight:600;text-decoration:none;border:1px solid transparent;cursor:pointer}}
.btn.p{{background:var(--ac);color:#fff}}.btn.g{{background:transparent;color:var(--fg);border-color:var(--ln)}}
.em{{text-align:center;color:var(--mu);font-size:13px;padding:12px 0}}</style></head><body><main class="card">
<h1>{title}</h1><div class="sub">{summary}</div>
<section class="sec"><div class="sh"><span>{}</span></div>
<div class="drop" id="drop"><div class="dt">{}</div><input id="pick" type="file" multiple hidden></div><div class="q" id="q"></div></section>
<section class="sec"><div class="sh"><span>{}</span><button class="btn g" id="all" type="button" style="display:none;padding:4px 10px;font-size:12px">{}</button></div><div class="list" id="list"></div></section>
</main><script>
const BASE="/s/{}",L={{dl:"{}",pre:"{}",em:"{}",wait:"{}",ok:"{}",rej:"{}"}};
const drop=document.getElementById('drop'),pick=document.getElementById('pick'),qEl=document.getElementById('q'),listEl=document.getElementById('list'),dlAll=document.getElementById('all');
const esc=s=>String(s).replace(/[&<>"']/g,c=>({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c]));
const fmtB=b=>{{if(b<1024)return b+' B';const u=['B','KB','MB','GB'];let i=0;while(b>=1024&&i<3){{b/=1024;i++;}}return b.toFixed(1)+' '+u[i];}};
const jobs=new Map();
function applyState(st){{
  const items=st.files||[];dlAll.style.display=items.length>1?'inline-flex':'none';
  listEl.innerHTML=items.length?items.map(it=>{{const dl=BASE+'/file/'+it.index,pre=it.media?`<a class="btn g" href="${{dl}}?inline=1" target="_blank" rel="noopener">${{L.pre}}</a>`:'';return `<div class="row"><div class="meta"><div class="name">${{esc(it.rel)}}</div><div class="size">${{esc(it.size)}}</div></div><div class="ops">${{pre}}<a class="btn p" href="${{dl}}" download="${{esc(it.name)}}">${{L.dl}}</a></div></div>`;}}).join(''):`<div class="em">${{L.em}}</div>`;
  let hasPend=false;
  for(const r of(st.receipts||[])){{
    if(r.state==='pending')hasPend=true;
    const j=jobs.get(r.id);if(!j)continue;
    if(r.state==='saved'){{j.fl.className='fl ok';j.st.textContent=L.ok;}}
    else if(r.state==='rejected'){{j.fl.className='fl er';j.st.textContent=L.rej;}}
  }}
  return hasPend;
}}
let poll=null;
function ensurePoll(){{if(poll)return;poll=setInterval(async()=>{{try{{const r=await fetch(BASE+'/state',{{cache:'no-store'}});if(r.ok&&!applyState(await r.json())){{clearInterval(poll);poll=null;}}}}catch{{}}}},1200);}}
applyState({init_json});
dlAll.onclick=()=>document.querySelectorAll('#list a[download]').forEach((a,i)=>setTimeout(()=>a.click(),i*350));
const pending=[];let busy=false;
function enqueue(files){{for(const f of files){{const row=document.createElement('div');row.className='qr';row.innerHTML=`<div class="qt"><span class="qn">${{esc(f.name)}}</span><span class="qs">${{fmtB(f.size)}}</span></div><div class="bar"><div class="fl"></div></div>`;qEl.prepend(row);pending.push({{file:f,st:row.querySelector('.qs'),fl:row.querySelector('.fl')}});}}if(!busy)drain();}}
async function drain(){{busy=true;while(pending.length)await upOne(pending.shift());busy=false;}}
function upOne(j){{return new Promise(res=>{{const x=new XMLHttpRequest(),t0=Date.now();x.open('PUT',BASE+'/upload?name='+encodeURIComponent(j.file.name),true);x.upload.onprogress=e=>{{if(e.lengthComputable&&e.total>0){{const p=Math.min(100,Math.round(e.loaded*100/e.total)),sec=Math.max(.1,(Date.now()-t0)/1000);j.fl.style.width=p+'%';j.st.textContent=p+'% · '+fmtB(e.loaded/sec)+'/s';}}}};x.onload=()=>{{try{{const d=JSON.parse(x.responseText);if(x.status===200&&d.ok){{j.fl.style.width='100%';j.fl.className='fl wn';j.st.textContent=L.wait;jobs.set(d.id,j);ensurePoll();return res();}}}}catch{{}}j.fl.className='fl er';j.st.textContent='Error ('+x.status+')';res();}};x.onerror=()=>{{j.fl.className='fl er';j.st.textContent='Error';res();}};x.send(j.file);}});}}
drop.onclick=()=>pick.click();pick.onchange=()=>{{if(pick.files.length)enqueue(pick.files);pick.value='';}};
drop.ondragover=e=>{{e.preventDefault();drop.classList.add('over');}};drop.ondragleave=()=>drop.classList.remove('over');
drop.ondrop=e=>{{e.preventDefault();drop.classList.remove('over');if(e.dataTransfer.files.length)enqueue(e.dataTransfer.files);}};
</script></body></html>"#,
        escape_html(t_upload), escape_html(t_drop), escape_html(t_files), escape_html(t_dl_all),
        sess.token, escape_json(t_dl), escape_json(t_pre), escape_json(t_empty), escape_json(t_wait), escape_json(t_saved), escape_json(t_rej),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_upload_filenames_and_windows_reserved_names() {
        assert_eq!(sanitize_upload_name("../../evil.txt").as_deref(), Some("evil.txt"));
        assert_eq!(sanitize_upload_name("%E6%B5%8B%E8%AF%95%201.pdf").as_deref(), Some("测试 1.pdf"));
        assert_eq!(sanitize_upload_name("CON.txt").as_deref(), Some("_CON.txt"));
        assert_eq!(sanitize_upload_name("nul").as_deref(), Some("_nul"));
        assert_eq!(sanitize_upload_name(".."), None);
        assert_eq!(sanitize_upload_name("   "), None);
        assert_eq!(escape_json("</script>\"'"), "\\u003c/script>\\\"'");
    }

    #[test]
    fn parses_http_byte_ranges_and_rejects_invalid() {
        assert_eq!(parse_range("bytes=0-15", 100), Some((0, 15)));
        assert_eq!(parse_range("bytes=50-", 100), Some((50, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=50-200", 100), Some((50, 99)));
        assert_eq!(parse_range("bytes=100-110", 100), None);
        assert_eq!(parse_range("bytes=20-10", 100), None);
    }

    #[test]
    fn upload_stages_until_pc_accepts_or_rejects() {
        let dir = env::temp_dir().join(format!("rx-lan-confirm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("out.txt");
        fs::write(&src, b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ").unwrap();

        let running = start(std::slice::from_ref(&src), dir.clone(), 0).expect("starts");
        let port = running.host.port;
        let path = running.payload.nics[0].url.split_once(&format!(":{port}")).unwrap().1.to_string();
        let (_payload, host) = running.into_parts();

        // 1. Download Range 206
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path}/file/0 HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=10-19\r\nConnection: close\r\n\r\n").unwrap();
        let mut resp = Vec::new();
        s.read_to_end(&mut resp).unwrap();
        let txt = String::from_utf8_lossy(&resp);
        assert!(txt.starts_with("HTTP/1.1 206 Partial Content"));
        assert!(txt.ends_with("ABCDEFGHIJ"));

        // 2. Upload file A: MUST stay staged (NOT yet written to `dir`!)
        let mut u = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(u, "PUT {path}/upload?name=rejected.txt HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 4\r\nConnection: close\r\n\r\nNOPE").unwrap();
        let mut ur = Vec::new(); u.read_to_end(&mut ur).unwrap();
        assert!(String::from_utf8_lossy(&ur).starts_with("HTTP/1.1 200 OK"));
        assert!(!dir.join("rejected.txt").exists(), "must not auto-save before confirmation");
        assert_eq!(host.pending_summary().unwrap().count, 1);

        // 3. Reject: file never touches `dir`
        host.reject_pending();
        assert!(host.pending_summary().is_none());
        assert!(!dir.join("rejected.txt").exists());

        // 4. Upload file B and Accept: now saved cleanly to `dir`
        let body = b"hello confirmed!";
        let mut u2 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(u2, "PUT {path}/upload?name=%E6%89%8B%E6%9C%BA.txt HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        u2.write_all(body).unwrap();
        let mut ur2 = Vec::new(); u2.read_to_end(&mut ur2).unwrap();
        assert!(!dir.join("手机.txt").exists());
        assert_eq!(host.accept_pending().unwrap(), 1);
        assert_eq!(fs::read(dir.join("手机.txt")).unwrap(), body);

        host.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
