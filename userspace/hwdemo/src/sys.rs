// SPDX-License-Identifier: GPL-2.0-only
//! Status probes and the hardware tests behind the System page. They use the
//! bring-up initramfs tools (wifi-up, iw, btmgmt).

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Duration;

fn read(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// Run a shell command; returns whether it succeeded and its output.
fn sh(cmd: &str) -> (bool, String) {
    match Command::new("sh").arg("-c").arg(format!("{cmd} 2>&1")).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()),
        Err(e) => (false, e.to_string()),
    }
}

/// Run btmgmt for at most `secs` seconds. It quits without doing anything
/// when its stdin is at EOF, so a pipe is held open while it runs.
fn btmgmt(args: &[&str], secs: u32) -> String {
    let child = Command::new("btmgmt")
        .arg("--timeout")
        .arg(secs.to_string())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return e.to_string(),
    };
    let _stdin = child.stdin.take();
    match child.wait_with_output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
        Err(e) => e.to_string(),
    }
}

fn wait_for(path: &str, secs: u32) -> bool {
    for _ in 0..secs * 2 {
        if Path::new(path).exists() {
            return true;
        }
        sleep(Duration::from_millis(500));
    }
    Path::new(path).exists()
}

/// Not powered over USB.
pub fn on_battery() -> bool {
    read("/sys/class/power_supply/pm660-charger/online").as_deref() == Some("0")
}

pub struct Battery {
    pub percent: u32,
    pub status: String,
    pub millivolts: u32,
    pub celsius: f32,
}

pub fn battery() -> Battery {
    let b = "/sys/class/power_supply/qcom-battery";
    let num = |f: &str| read(&format!("{b}/{f}")).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    Battery {
        percent: num("capacity") as u32,
        status: read(&format!("{b}/status")).unwrap_or_default(),
        millivolts: (num("voltage_now") / 1000) as u32,
        celsius: num("temp") as f32 / 10.0,
    }
}

fn ipv4() -> Option<String> {
    let (_, out) = sh("ip -4 addr show wlan0");
    let cidr = out.split_whitespace().skip_while(|w| *w != "inet").nth(1)?;
    Some(cidr.split('/').next().unwrap_or(cidr).to_string())
}

/// The SSID wpa_supplicant is associated with.
pub fn connected_ssid() -> Option<String> {
    let (ok, out) = sh("wpa_cli -i wlan0 status");
    if !ok || !out.contains("wpa_state=COMPLETED") {
        return None;
    }
    out.lines().find_map(|l| l.strip_prefix("ssid=")).map(str::to_string)
}

#[derive(Clone, PartialEq, Eq)]
pub struct WifiStatus {
    pub text: String,
    /// The network it is connected to.
    pub ssid: Option<String>,
}

pub fn wifi_status() -> WifiStatus {
    if !Path::new("/sys/class/net/wlan0").exists() {
        return WifiStatus { text: "Off".into(), ssid: None };
    }
    let ssid = connected_ssid();
    let text = match (&ssid, ipv4()) {
        (Some(ssid), Some(ip)) => format!("{ssid}, {ip}"),
        (Some(ssid), None) => format!("{ssid}, no address"),
        _ => "Not connected".into(),
    };
    WifiStatus { text, ssid }
}

pub fn bt_state() -> String {
    if Path::new("/sys/class/bluetooth/hci0").exists() { "hci0 present".into() } else { "off".into() }
}

/// Frontlight banks: warm (a) and cool (b), 0..=255.
pub fn light(bank: usize) -> u32 {
    let path = format!("/sys/class/backlight/frontlight-{}/brightness", ["a", "b"][bank]);
    read(&path).and_then(|s| s.parse().ok()).unwrap_or(0)
}

pub fn set_light(bank: usize, v: u32) {
    let _ = fs::write(format!("/sys/class/backlight/frontlight-{}/brightness", ["a", "b"][bank]), v.to_string());
}

/// Bring up the modem and ath10k (Bluetooth needs them too).
fn wifi_up(progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if Path::new("/sys/class/net/wlan0").exists() {
        return Ok(());
    }
    progress("Starting the modem and ath10k...");
    let (_, out) = sh("wifi-up");
    let _ = fs::write("/tmp/hwdemo-wifi-up.log", out);
    if !wait_for("/sys/class/net/wlan0", 10) {
        return Err("no wlan0, see /tmp/hwdemo-wifi-up.log".into());
    }
    Ok(())
}

pub struct Network {
    /// Raw SSID bytes, for connecting.
    pub ssid: Vec<u8>,
    pub name: String,
    pub dbm: i32,
    pub secure: bool,
}

/// iw prints SSID bytes that are not printable ASCII as \xNN.
fn unescape_ssid(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'x') {
            if let Some(v) = s.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Networks by SSID, strongest first.
pub fn wifi_scan(progress: &mut dyn FnMut(&str)) -> Result<Vec<Network>, String> {
    wifi_up(progress)?;
    progress("Scanning...");
    sh("ip link set wlan0 up");
    let mut out = String::new();
    for _ in 0..3 {
        let (ok, o) = sh("iw dev wlan0 scan");
        out = o;
        if ok {
            break;
        }
        sleep(Duration::from_secs(2));
    }
    // BSS blocks: "BSS <mac>(on wlan0)", then "\tcapability: ESS Privacy ...",
    // "\tsignal: -45.00 dBm", "\tSSID: name", and "\tRSN:" or "\tWPA:" if secured
    let mut bss: Vec<Network> = Vec::new();
    for l in out.lines() {
        let t = l.trim();
        if l.starts_with("BSS ") {
            bss.push(Network { ssid: Vec::new(), name: String::new(), dbm: -100, secure: false });
        }
        let Some(n) = bss.last_mut() else { continue };
        if let Some(s) = t.strip_prefix("signal: ") {
            n.dbm = s.split_whitespace().next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(-100.0) as i32;
        } else if let Some(s) = t.strip_prefix("SSID: ") {
            n.ssid = unescape_ssid(s);
            n.name = String::from_utf8_lossy(&n.ssid).into_owned();
        } else if t.starts_with("RSN:") || t.starts_with("WPA:") || (t.starts_with("capability:") && t.contains("Privacy")) {
            n.secure = true;
        }
    }
    if bss.is_empty() {
        return Err(format!("nothing found: {}", out.lines().next().unwrap_or("")));
    }
    // One entry per SSID, the strongest; hidden networks cannot be picked
    bss.sort_by(|a, b| b.dbm.cmp(&a.dbm));
    let mut nets: Vec<Network> = Vec::new();
    for n in bss {
        if !n.ssid.is_empty() && !nets.iter().any(|m| m.ssid == n.ssid) {
            nets.push(n);
        }
    }
    Ok(nets)
}

/// Associate with `ssid` (WPA/WPA2/WPA3 personal with `psk`, open without)
/// and get an address by DHCP. Returns the address.
pub fn wifi_connect(ssid: &[u8], psk: Option<&str>, progress: &mut dyn FnMut(&str)) -> Result<String, String> {
    wifi_up(progress)?;
    progress("Associating");
    sh("killall -q udhcpc wpa_supplicant; sleep 0.5; mkdir -p /var/run/wpa_supplicant");
    // The SSID in hex needs no quoting; the passphrase is taken up to the last quote
    let hex: String = ssid.iter().map(|b| format!("{b:02x}")).collect();
    let security = match psk {
        Some(p) => format!("\tkey_mgmt=WPA-PSK WPA-PSK-SHA256 SAE\n\tieee80211w=1\n\tpsk=\"{p}\"\n"),
        None => "\tkey_mgmt=NONE\n".to_string(),
    };
    let conf = format!("ctrl_interface=/var/run/wpa_supplicant\nnetwork={{\n\tssid={hex}\n{security}}}\n");
    fs::write("/tmp/hwdemo-wpa.conf", conf).map_err(|e| e.to_string())?;
    let _ = fs::remove_file("/tmp/hwdemo-wpa.log");
    let (ok, out) = sh("wpa_supplicant -B -i wlan0 -c /tmp/hwdemo-wpa.conf -f /tmp/hwdemo-wpa.log");
    if !ok {
        return Err(format!("wpa_supplicant: {}", out.lines().last().unwrap_or("")));
    }
    let mut associated = false;
    for _ in 0..40 {
        sleep(Duration::from_millis(500));
        if connected_ssid().is_some() {
            associated = true;
            break;
        }
        let log = fs::read_to_string("/tmp/hwdemo-wpa.log").unwrap_or_default();
        if log.contains("WRONG_KEY") || log.contains("4-Way Handshake failed") {
            sh("killall -q wpa_supplicant");
            return Err("wrong password".into());
        }
    }
    if !associated {
        sh("killall -q wpa_supplicant");
        return Err("could not associate, see /tmp/hwdemo-wpa.log".into());
    }
    progress("Getting an address");
    sh("udhcpc -i wlan0 -s /bin/udhcpc-script -q -n -t 5 -T 2");
    ipv4().ok_or_else(|| "no DHCP lease".to_string())
}

/// Bluetooth devices as (RSSI dBm, name or address), strongest first.
pub fn bt_scan(progress: &mut dyn FnMut(&str)) -> Result<Vec<(i32, String)>, String> {
    // The WCN3990 Bluetooth side only powers up once the WLAN firmware runs
    wifi_up(progress)?;
    if !Path::new("/sys/class/bluetooth/hci0").exists() {
        progress("Loading hci_uart...");
        sh("modprobe hci_uart");
        if !wait_for("/sys/class/bluetooth/hci0", 15) {
            return Err("no hci0 after modprobe hci_uart".into());
        }
        sleep(Duration::from_secs(2));
    }
    for cmd in ["le", "power"] {
        let out = btmgmt(&[cmd, "on"], 5);
        if !out.contains("complete") {
            return Err(format!("btmgmt {cmd} on: {}", out.lines().last().unwrap_or("no reply")));
        }
    }
    progress("Discovering for 12 s...");
    let out = btmgmt(&["find"], 12);
    // "hci0 dev_found: AA:BB:CC:DD:EE:FF type LE Random rssi -71 flags 0x0000",
    // optionally followed by "name <name>"
    let mut devs: Vec<(String, i32, String)> = Vec::new();
    for l in out.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let Some(i) = w.iter().position(|&s| s == "dev_found:") {
            let addr = w.get(i + 1).unwrap_or(&"").to_string();
            let rssi = w.iter().position(|&s| s == "rssi").and_then(|i| w.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(0);
            match devs.iter_mut().find(|d| d.0 == addr) {
                Some(d) => d.1 = rssi,
                None => devs.push((addr, rssi, String::new())),
            }
        } else if let (Some(name), Some(d)) = (l.trim().strip_prefix("name "), devs.last_mut()) {
            d.2 = name.to_string();
        }
    }
    let mut devs: Vec<(i32, String)> = devs.into_iter().map(|(a, r, n)| (r, if n.is_empty() { a } else { n })).collect();
    devs.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(devs)
}

/// Leave the network: stop wpa_supplicant and DHCP, drop the address.
pub fn wifi_disconnect() {
    sh("wpa_cli -i wlan0 disconnect; killall -q udhcpc wpa_supplicant; ip addr flush dev wlan0");
}

/// GET `path` from `host` over plain HTTP/1.0 (no chunked encoding).
/// Returns the body and the time it took.
fn http_get(host: &str, path: &str) -> Result<(String, Duration), String> {
    let t = std::time::Instant::now();
    let addr = (host, 80).to_socket_addrs().map_err(|e| format!("{host}: {e}"))?.next().ok_or(format!("{host}: no address"))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("{host}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(8))).map_err(|e| e.to_string())?;
    let req = format!("GET {path} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: crema-hwdemo\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| format!("{host}: {e}"))?;
    let mut resp = Vec::new();
    s.read_to_end(&mut resp).map_err(|e| format!("{host}: {e}"))?;
    let resp = String::from_utf8_lossy(&resp).into_owned();
    let (head, body) = resp.split_once("\r\n\r\n").ok_or(format!("{host}: bad response"))?;
    let status = head.lines().next().unwrap_or("");
    if !status.contains(" 200") {
        return Err(format!("{host}: {status}"));
    }
    Ok((body.to_string(), t.elapsed()))
}

/// The value of `key` in flat JSON: a string (with simple escapes) or a
/// number, as text.
fn json_field(json: &str, key: &str) -> Option<String> {
    let rest = &json[json.find(&format!("\"{key}\""))? + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    match rest.strip_prefix('"') {
        Some(s) => {
            let mut out = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => return Some(out),
                    '\\' => out.push(chars.next()?),
                    c => out.push(c),
                }
            }
            None
        }
        None => Some(rest.split([',', '}']).next()?.trim().to_string()),
    }
}

/// Set the system clock from an SNTP server.
fn sntp(host: &str) -> Result<(), String> {
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(Duration::from_secs(4))).map_err(|e| e.to_string())?;
    // LI 0, version 4, client mode
    let mut pkt = [0u8; 48];
    pkt[0] = 0x23;
    sock.send_to(&pkt, (host, 123)).map_err(|e| format!("{host}: {e}"))?;
    let n = sock.recv(&mut pkt).map_err(|e| format!("{host}: {e}"))?;
    if n < 48 {
        return Err(format!("{host}: short reply"));
    }
    // Transmit timestamp: seconds since 1900 and a 32-bit fraction
    let secs = u32::from_be_bytes(pkt[40..44].try_into().unwrap()) as i64 - 2_208_988_800;
    let frac = u32::from_be_bytes(pkt[44..48].try_into().unwrap()) as i64;
    // SAFETY: all-zero is a valid timespec
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    ts.tv_sec = secs as _;
    ts.tv_nsec = ((frac * 1_000_000_000) >> 32) as _;
    // SAFETY: plain syscall with a valid timespec
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

pub struct NetInfo {
    /// Public address and provider, with the round trip of the first request.
    pub internet: String,
    /// Place and weather.
    pub weather: String,
    /// Local time offset from UTC in seconds.
    pub utc_offset: i64,
    pub clock_set: bool,
}

/// Prove the connection works: where the public address is (ip-api.com),
/// the weather there (wttr.in), and the time (pool.ntp.org).
pub fn internet_check(progress: &mut dyn FnMut(&str)) -> Result<NetInfo, String> {
    progress("Asking ip-api.com");
    let (geo, took) = http_get("ip-api.com", "/json/?fields=status,message,countryCode,city,isp,query,offset,lat,lon")?;
    if json_field(&geo, "status").as_deref() != Some("success") {
        return Err(format!("ip-api.com: {}", json_field(&geo, "message").unwrap_or_default()));
    }
    let field = |k: &str| json_field(&geo, k).unwrap_or_default();
    let internet = format!("{}, {}, {} ms", field("query"), field("isp"), took.as_millis());
    progress("Asking wttr.in");
    let path = format!("/{},{}?format=%C,+%t,+wind+%w&m", field("lat"), field("lon"));
    let weather = match http_get("wttr.in", &path) {
        Ok((w, _)) => format!("{}, {}: {}", field("city"), field("countryCode"), w.trim()),
        Err(e) => format!("{}, {}: {e}", field("city"), field("countryCode")),
    };
    progress("Setting the clock");
    let clock_set = sntp("pool.ntp.org").map_err(|e| eprintln!("hwdemo: sntp: {e}")).is_ok();
    Ok(NetInfo { internet, weather, utc_offset: field("offset").parse().unwrap_or(0), clock_set })
}
