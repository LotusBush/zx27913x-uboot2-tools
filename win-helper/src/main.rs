#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::io::{self, BufWriter, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::fs::File;
use std::thread;
use std::time::{Duration, Instant};

type HWND = *mut c_void;
type HINSTANCE = *mut c_void;
type HICON = *mut c_void;
type HCURSOR = *mut c_void;
type HBRUSH = *mut c_void;
type HFONT = *mut c_void;
type LRESULT = isize;
type WPARAM = usize;
type LPARAM = isize;

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF0000;
const WS_VISIBLE: u32 = 0x10000000;
const WS_CHILD: u32 = 0x40000000;
const WS_BORDER: u32 = 0x00800000;
const WS_VSCROLL: u32 = 0x00200000;
const WS_TABSTOP: u32 = 0x00010000;
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_READONLY: u32 = 0x0800;
const BS_PUSHBUTTON: u32 = 0;
const SW_SHOW: i32 = 5;
const WM_SETFONT: u32 = 0x0030;
const WM_COMMAND: u32 = 0x0111;
const WM_DESTROY: u32 = 0x0002;
const WM_NULL: u32 = 0;
const BN_CLICKED: u32 = 0;

const ID_IP: i32 = 101;
const ID_PORT: i32 = 102;
const ID_USER: i32 = 103;
const ID_PASS: i32 = 104;
const ID_BTN: i32 = 105;
const ID_STATUS: i32 = 106;
const ID_BTN_BACK: i32 = 107;
const MB_YESNOCANCEL: u32 = 0x00000003;
const MB_ICONQUESTION: u32 = 0x00000020;
const IDYES: i32 = 6;
const IDNO: i32 = 7;
const IDCANCEL: i32 = 2;

#[repr(C)]
struct WNDCLASSW {
    style: u32,
    lpfnWndProc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: HICON,
    hCursor: HCURSOR,
    hbrBackground: HBRUSH,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
}
#[repr(C)]
struct POINT { x: i32, y: i32 }
#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    time: u32,
    pt: POINT,
    lPrivate: u32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(dx: u32, class: *const u16, title: *const u16, style: u32,
                       x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: *mut c_void,
                       inst: HINSTANCE, param: *mut c_void) -> HWND;
    fn ShowWindow(hwnd: HWND, cmd: i32) -> i32;
    fn UpdateWindow(hwnd: HWND) -> i32;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn DefWindowProcW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn SendMessageW(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn SetWindowTextW(hwnd: HWND, text: *const u16) -> i32;
    fn GetWindowTextW(hwnd: HWND, buf: *mut u16, max: i32) -> i32;
    fn GetWindowTextLengthW(hwnd: HWND) -> i32;
    fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
    fn PostQuitMessage(code: i32);
    fn LoadCursorW(inst: HINSTANCE, name: *const u16) -> HCURSOR;
    fn GetDlgItem(hwnd: HWND, id: i32) -> HWND;
    fn MessageBoxW(hwnd: HWND, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn CreateFontW(h: i32, w: i32, esc: i32, orient: i32, weight: i32, italic: u32,
                   underline: u32, strike: u32, charset: u32, outprec: u32, clipprec: u32,
                   quality: u32, pitch: u32, face: *const u16) -> HFONT;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
    fn GetLocalTime(st: *mut SYSTEMTIME);
}
#[repr(C)]
struct SYSTEMTIME { year: u16, month: u16, dow: u16, day: u16, hour: u16, minute: u16, second: u16, ms: u16 }

fn local_stamp() -> String {
    unsafe {
        let mut st: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut st);
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}", st.year, st.month, st.day, st.hour, st.minute, st.second)
    }
}
#[link(name = "gdi32")]
extern "system" {
    fn DeleteObject(obj: *mut c_void) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn get_text(hwnd: HWND) -> String {
    let n = GetWindowTextLengthW(hwnd);
    if n <= 0 { return String::new(); }
    let mut buf = vec![0u16; n as usize + 2];
    let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), n + 1);
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

unsafe fn ui_log(main: HWND, line: &str) {
    let edit = GetDlgItem(main, ID_STATUS);
    let mut cur = get_text(edit);
    if !cur.is_empty() && !cur.ends_with('\n') { cur.push_str("\r\n"); }
    cur.push_str(line);
    cur.push_str("\r\n");
    if cur.len() > 200_000 {
        let cut = cur.len() - 150_000;
        cur = cur[cut..].to_string();
    }
    let w = wide(&cur);
    SendMessageW(edit, 0x000C, 0, w.as_ptr() as LPARAM); // WM_SETTEXT
    SendMessageW(edit, 0x00B1, cur.len(), -1); // EM_SETSEL
    SendMessageW(edit, 0x00B7, 0, 0); // EM_SCROLLCARET
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = ((wp >> 16) & 0xFFFF) as u32;
            if id == ID_BTN && code == BN_CLICKED {
                start_flash(hwnd);
                return 0;
            }
            if id == ID_BTN_BACK && code == BN_CLICKED {
                start_backup(hwnd);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DESTROY => { PostQuitMessage(0); 0 }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn mk_control(class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, parent: HWND, id: i32, font: HFONT) -> HWND {
    let c = wide(class);
    let t = wide(text);
    let hw = CreateWindowExW(0, c.as_ptr(), t.as_ptr(), style | WS_CHILD | WS_VISIBLE,
                             x, y, w, h, parent, id as *mut c_void, GetModuleHandleW(std::ptr::null()), std::ptr::null_mut());
    if !font.is_null() { SendMessageW(hw, WM_SETFONT, font as WPARAM, 1); }
    hw
}

unsafe fn set_busy(hwnd: HWND, busy: bool) {
    EnableWindow(GetDlgItem(hwnd, ID_BTN), if busy { 0 } else { 1 });
    EnableWindow(GetDlgItem(hwnd, ID_BTN_BACK), if busy { 0 } else { 1 });
}

unsafe fn read_fields(hwnd: HWND) -> (String, u16, String, String) {
    let ip = get_text(GetDlgItem(hwnd, ID_IP));
    let port: u16 = get_text(GetDlgItem(hwnd, ID_PORT)).trim().parse().unwrap_or(23);
    let user = get_text(GetDlgItem(hwnd, ID_USER));
    let pass = get_text(GetDlgItem(hwnd, ID_PASS));
    (ip.trim().to_string(), port, user.trim().to_string(), pass.trim().to_string())
}

unsafe fn start_flash(hwnd: HWND) {
    let (ip, port, user, pass) = read_fields(hwnd);
    if ip.is_empty() { ui_log(hwnd, "[错误] 请填写设备 IP"); return; }
    let msg = wide("刷入前是否先备份设备全部分区？\n\n是：先备份到程序目录 backup\\设备名\\ 再刷入\n否：不备份，直接刷入\n取消：停止");
    let cap = wide("一键刷入 zx27913x-uboot2");
    let ans = MessageBoxW(hwnd, msg.as_ptr(), cap.as_ptr(), MB_YESNOCANCEL | MB_ICONQUESTION);
    if ans == IDCANCEL { ui_log(hwnd, "已取消刷入。"); return; }
    let do_backup = ans == IDYES;
    set_busy(hwnd, true);
    let h = hwnd as isize;
    thread::spawn(move || {
        let r = run_flash(h as HWND, &ip, port, &user, &pass, do_backup);
        if let Err(e) = r { unsafe { ui_log(h as HWND, &format!("[失败] {e}")); } }
        unsafe { set_busy(h as HWND, false); }
    });
}

unsafe fn start_backup(hwnd: HWND) {
    let (ip, port, user, pass) = read_fields(hwnd);
    if ip.is_empty() { ui_log(hwnd, "[错误] 请填写设备 IP"); return; }
    set_busy(hwnd, true);
    let h = hwnd as isize;
    thread::spawn(move || {
        let r = run_backup(h as HWND, &ip, port, &user, &pass);
        if let Err(e) = r { unsafe { ui_log(h as HWND, &format!("[失败] {e}")); } }
        unsafe { set_busy(h as HWND, false); }
    });
}

// ---------------- Telnet ----------------
struct Telnet {
    stream: TcpStream,
    buf: Vec<u8>,
    seq: u32,
}

impl Telnet {
    fn connect(ip: &str, port: u16) -> io::Result<Self> {
        let addr = format!("{ip}:{port}");
        let mut last = None;
        let mut stream = None;
        for _ in 0..3 {
            match TcpStream::connect(&addr) {
                Ok(s) => { stream = Some(s); break; }
                Err(e) => { last = Some(e); thread::sleep(Duration::from_millis(300)); }
            }
        }
        let stream = stream.ok_or_else(|| last.unwrap_or_else(|| io::Error::new(io::ErrorKind::Other, "connect failed")))?;
        stream.set_read_timeout(Some(Duration::from_millis(50)))?;
        stream.set_nodelay(true)?;
        Ok(Self { stream, buf: Vec::new(), seq: 1000 })
    }

    fn write_raw(&mut self, data: &[u8]) -> io::Result<()> {
        self.stream.write_all(data)?;
        self.stream.flush()
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.write_raw(format!("{line}\n").as_bytes())
    }

    fn pump(&mut self, wait_ms: u64) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_millis(wait_ms);
        let mut tmp = [0u8; 4096];
        loop {
            match self.stream.read(&mut tmp) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Telnet 连接被关闭")),
                Ok(n) => {
                    let mut i = 0;
                    while i < n {
                        let b = tmp[i];
                        if b == 255 {
                            if i + 2 < n {
                                let cmd = tmp[i + 1];
                                let opt = tmp[i + 2];
                                let reply = match cmd {
                                    251 | 252 => Some([255, 254, opt]),
                                    253 | 254 => Some([255, 252, opt]),
                                    _ => None,
                                };
                                if let Some(r) = reply { let _ = self.write_raw(&r); }
                                i += 3;
                            } else { break; }
                        } else {
                            if b != 0 { self.buf.push(b); }
                            i += 1;
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
            if Instant::now() >= deadline { break; }
        }
        Ok(())
    }

    fn read_until(&mut self, pats: &[&str], timeout_ms: u64) -> io::Result<String> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let text = String::from_utf8_lossy(&self.buf).to_string();
            for p in pats {
                if let Some(idx) = text.find(p) {
                    let end = idx + p.len();
                    let out = text[..end].to_string();
                    self.buf.drain(..end);
                    return Ok(out);
                }
            }
            if Instant::now() >= deadline {
                let got = text;
                self.buf.clear();
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("等待 {} 超时，已收到: {}", pats.join("/"), got)));
            }
            self.pump(200)?;
        }
    }

    fn login(&mut self, user: &str, pass: &str) -> io::Result<String> {
        let first = self.read_until(&["ogin:", "assword:", "# ", "$ "], 8000)?;
        let mut transcript = first.clone();
        if first.contains("ogin:") {
            self.write_line(user)?;
            let p = self.read_until(&["assword:"], 8000)?;
            transcript.push_str(&p);
            self.write_line(pass)?;
        } else if first.contains("assword:") {
            self.write_line(pass)?;
        } else {
            return Ok(transcript);
        }
        let out = self.read_until(&["# ", "/ #", "~ #", "$ ", "~ $", "> ", "#", "$"], 8000)?;
        transcript.push_str(&out);
        let low = out.to_lowercase();
        if low.contains("incorrect") || low.contains("login failed") || low.contains("authentication failure") || low.contains("access denied") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Telnet 登录失败（用户名或密码错误）"));
        }
        Ok(transcript)
    }

    fn prompt_is_root(&self) -> bool {
        let t = String::from_utf8_lossy(&self.buf);
        t.trim_end().ends_with('#')
    }

    fn last_prompt_text(&self) -> String {
        let t = String::from_utf8_lossy(&self.buf).to_string();
        t.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
    }

    /// ZTE third-party units log in as a non-root admin shell (`~ $`); root is
    /// reached with `su` using the per-model fixed privilege password.
    fn escalate(&mut self, pass: &str, log: &dyn Fn(&str)) -> io::Result<()> {
        log(&format!("当前为非特权模式（提示符 {}），尝试 su 提权 ...", self.last_prompt_text()));
        self.write_line("su")?;
        let p = self.read_until(&["assword:", "# ", "~ #", "/ #", "$ ", "~ $", "#", "$"], 4000)?;
        if p.to_lowercase().contains("assword") {
            self.write_line(pass)?;
        }
        let out = self.read_until(&["# ", "~ #", "/ #", "#", "$ ", "~ $", "$"], 8000)?;
        let tail = format!("{p}{out}");
        let low = out.to_lowercase();
        if low.contains("incorrect") || low.contains("authentication failure") || low.contains("access denied") || low.contains("su:") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("su 提权失败: {}", tail.trim())));
        }
        let is_root = out.trim_end().ends_with('#');
        let cur = out.trim().lines().last().unwrap_or("").trim().to_string();
        if is_root {
            log(&format!("提权成功，进入特权模式（提示符 {}）", cur));
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("su 提权后仍未进入特权模式（提示符 {}），收到: {}", cur, tail.trim())))
        }
    }

    fn exec(&mut self, cmd: &str, timeout_ms: u64) -> io::Result<(String, i32)> {
        self.seq += 1;
        let tag = self.seq;
        let beg = format!("__BEG_{tag}__");
        let done = format!("__DONE_{tag}__:");
        let full = format!("echo __BEG_''{tag}__; {cmd}; echo __DONE_''{tag}__:$?");
        self.write_line(&full)?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut text;
        loop {
            text = String::from_utf8_lossy(&self.buf).to_string();
            if let Some(idx) = text.find(&done) {
                let after = idx + done.len();
                if text[after..].contains('\n') || text[after..].contains('\r') {
                    break;
                }
            }
            if Instant::now() >= deadline {
                let got = text;
                self.buf.clear();
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("命令超时: {cmd}，输出: {got}")));
            }
            self.pump(200)?;
        }
        let idx_done = text.find(&done).unwrap();
        let rest = &text[idx_done + done.len()..];
        let rc: i32 = rest.trim_start().chars().take_while(|c| c.is_ascii_digit())
            .collect::<String>().parse().unwrap_or(-1);
        let end = idx_done + done.len();
        let upto = text[..end].to_string();
        self.buf.drain(..end);
        let body = match upto.find(&beg) {
            Some(bi) => upto[bi + beg.len()..].trim_start_matches(['\r', '\n']).to_string(),
            None => upto,
        };
        // consume rest of done line and shell prompt
        let _ = self.read_until(&["# ", "/ #", "~ #", "$ ", "~ $", "> ", "#", "$"], 8000);
        Ok((body, rc))
    }
}

// ---------------- CRC32 + transfer ----------------
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

const ZX_RECV: &[u8] = include_bytes!("../assets/zx_recv.bin");
const RECV_PORT: u16 = 18089;

fn inject_receiver(tn: &mut Telnet, log: &dyn Fn(&str)) -> io::Result<()> {
    tn.exec("rm -f /tmp/zx_recv /upgtempfile/zx_recv && : > /tmp/zx_recv", 5000)?;
    log("注入设备端接收器 zx_recv ...");
    for chunk in ZX_RECV.chunks(96) {
        let mut s = String::from("printf '");
        for &b in chunk {
            if b == b'%' { s.push_str("%%"); }
            else if (32..=126).contains(&b) && b != b'\'' && b != b'\\' { s.push(b as char); }
            else { s.push_str(&format!("\\x{b:02x}")); }
        }
        s.push_str("' >> /tmp/zx_recv");
        let (_, rc) = tn.exec(&s, 8000)?;
        if rc != 0 { return Err(io::Error::new(io::ErrorKind::Other, "注入 zx_recv 失败")); }
    }
    tn.exec(&format!("chmod 755 /tmp/zx_recv && iptables -I INPUT -p tcp --dport {RECV_PORT} -j ACCEPT 2>/dev/null || true"), 8000)?;
    Ok(())
}

fn push_file(tn: &mut Telnet, ip: &str, remote: &str, data: &[u8], log: &dyn Fn(&str)) -> io::Result<()> {
    tn.exec(&format!("( /tmp/zx_recv {RECV_PORT} /tmp/{remote} </dev/null >/dev/null 2>&1 & )"), 8000)?;
    let mut stream = None;
    for _ in 0..40 {
        if let Ok(s) = TcpStream::connect(format!("{ip}:{RECV_PORT}")) { stream = Some(s); break; }
        thread::sleep(Duration::from_millis(100));
    }
    let mut stream = stream.ok_or_else(|| io::Error::new(io::ErrorKind::Other, "连接接收端口失败"))?;
    stream.write_all(data)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    let reply = reply.trim().to_string();
    let want = format!("{} {:08x}", data.len(), crc32(data));
    if reply != want {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("传输 {remote} 校验失败: 期望 '{want}' 实际 '{reply}'")));
    }
    log(&format!("  [OK] {remote} ({} 字节, CRC32={:08x})", data.len(), crc32(data)));
    Ok(())
}

// ---------------- workflow ----------------
fn find_file(dir: &PathBuf, names: &[&str]) -> Option<PathBuf> {
    for n in names {
        let p = dir.join(n);
        if p.is_file() { return Some(p); }
    }
    None
}

fn parse_mtd(output: &str) -> Vec<(u32, String, u64)> {
    let mut v = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if !line.starts_with("mtd") { continue; }
        let Some((head, rest)) = line.split_once(':') else { continue };
        if head[3..].chars().any(|c| !c.is_ascii_digit()) { continue; }
        let Ok(idx) = head[3..].parse::<u32>() else { continue };
        let mut it = rest.split_whitespace();
        let Some(sz) = it.next() else { continue };
        let _es = it.next();
        let Ok(size) = u64::from_str_radix(sz, 16) else { continue };
        if let (Some(a), Some(b)) = (rest.find('"'), rest.rfind('"')) {
            if b > a { v.push((idx, rest[a + 1..b].to_string(), size)); }
        }
    }
    v
}

/// Per-model table for the Windows helper.  ADDING A MODEL = append one entry
/// (+ its detect fn) below; never edit an existing entry or add model-name
/// branching in the shared workflow.
struct WinModel {
    profile: &'static str,
    title: &'static str,
    /// 设备型号名（归一化大写字母数字，如 "SKD848"）。非空 = 按设备名识别
    /// （parameter tags / Linux 设备名），兄弟机型分区结构相同也能区分。
    model_token: &'static str,
    /// ZTE third-party fixed `su` privilege password for this model.
    priv_pass: &'static str,
    /// Loader filename candidates in the exe directory, in priority order.
    loader_files: &'static [&'static str],
    detect: fn(&str, &[(u32, String, u64)]) -> bool,
}

/// 归一化机型名：大写 ASCII 字母数字（"SK-D848" / "SKD848 (ZX279131)" → "SKD848"）。
fn norm_model_token(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// 从 probe 输出的 ===MODEL=== 段提取设备名 token（每行/每个词归一化）。
fn probe_model_tokens(probe: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some((_, rest)) = probe.split_once("===MODEL===") else { return out };
    for line in rest.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("Linux ") || t.contains("===CMD===") { continue; }
        for tok in t.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',') {
            let n = norm_model_token(tok);
            if n.len() >= 4 && !out.contains(&n) { out.push(n); }
        }
    }
    out
}

fn detect_sg350h(_probe: &str, parts: &[(u32, String, u64)]) -> bool {
    let has = |name: &str, size: u64| parts.iter().any(|(_, n, s)| n == name && *s == size);
    has("GN25L95_datas", 0x100000) && has("others", 0x600000)
        && has("parameter tags", 0x400000)
        && (has("kernel0", 0x2000000) || has("loader", 0x200000)
            || has("ubiconcat0", 0x1e00000) || has("ubiconcat0", 0x1c00000))
}

fn detect_g7615v1(probe: &str, parts: &[(u32, String, u64)]) -> bool {
    let has = |name: &str, size: u64| parts.iter().any(|(_, n, s)| n == name && *s == size);
    let low = probe.to_lowercase();
    (has("u-boot", 0x300000) && (has("kernel1", 0x3000000) || has("rootfs1", 0x2420000)))
        || (low.contains("g7615") && has("dbus", 0x200000))
}

fn detect_skd848(probe: &str, _parts: &[(u32, String, u64)]) -> bool {
    // 创维系列按设备名识别（兄弟机型分区结构完全一样，不能用分区签名）。
    probe_model_tokens(probe).iter().any(|t| t == "SKD848")
}

fn detect_skd849(probe: &str, _parts: &[(u32, String, u64)]) -> bool {
    // 创维系列按设备名识别（兄弟机型分区结构完全一样，不能用分区签名）。
    probe_model_tokens(probe).iter().any(|t| t == "SKD849")
}

const MODELS: &[WinModel] = &[
    WinModel {
        profile: "sg350h",
        title: "SG350H (ZX279133)",
        model_token: "",
        priv_pass: "aDm8H%MdA",
        loader_files: &["sg350h_loader_env.bin", "sg350h_loader_slot.bin", "sg350h_loader.bin", "loader.uImage"],
        detect: detect_sg350h,
    },
    WinModel {
        profile: "g7615v1",
        title: "G7615V1 (ZX279132)",
        model_token: "",
        priv_pass: "",
        loader_files: &["g7615_loader.uImage", "g7615_loader.bin", "g7615_loader_env.bin", "loader.uImage"],
        detect: detect_g7615v1,
    },
    WinModel {
        profile: "skd848",
        title: "SKD848 (ZX279131)",
        model_token: "SKD848",
        priv_pass: "aDm8H%MdA",
        loader_files: &["skd848_loader_slot.bin", "skd848_loader.bin", "loader.uImage"],
        detect: detect_skd848,
    },
    WinModel {
        profile: "skd849",
        title: "SKD849 (ZX279131)",
        model_token: "SKD849",
        priv_pass: "aDm8H%MdA",
        loader_files: &["skd849_loader_slot.bin", "skd849_loader.bin", "loader.uImage"],
        detect: detect_skd849,
    },
];

fn detect_model(probe: &str, parts: &[(u32, String, u64)]) -> Option<&'static WinModel> {
    // 1) 设备名识别（probe 的 Linux 设备名；paramtag 在提权后用 zxtools model 复核）
    let toks = probe_model_tokens(probe);
    if let Some(m) = MODELS.iter().find(|m| !m.model_token.is_empty() && toks.iter().any(|t| t == m.model_token)) {
        return Some(m);
    }
    // 2) 旧的分区签名识别（仅用于未启用设备名识别的机型）
    MODELS.iter().find(|m| m.model_token.is_empty() && (m.detect)(probe, parts))
}

fn model_names() -> String {
    MODELS.iter().map(|m| m.profile).collect::<Vec<_>>().join(" / ")
}

fn backup_dir_for(exe_dir: &PathBuf, model: &WinModel) -> io::Result<PathBuf> {
    // 备份目录直接用设备名（profile id，如 sg350h），重复备份直接覆盖同名文件。
    // 只放安全字符，避免路径问题。
    let safe: String = model.profile.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let name = if safe.is_empty() { "device".to_string() } else { safe };
    let dir = exe_dir.join("backup").join(name);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[cfg(windows)]
fn tune_recv_buf(s: &TcpStream) {
    // Winsock 默认接收缓冲偏小；尽量放大以提升大分区回传吞吐（失败忽略）
    use std::os::windows::io::AsRawSocket;
    extern "system" {
        fn setsockopt(s: usize, level: i32, optname: i32, optval: *const i8, optlen: i32) -> i32;
    }
    const SOL_SOCKET: i32 = 0xffff;
    const SO_RCVBUF: i32 = 0x1002;
    let sz: i32 = 4 * 1024 * 1024;
    unsafe {
        setsockopt(s.as_raw_socket() as usize, SOL_SOCKET, SO_RCVBUF, &sz as *const i32 as *const i8, std::mem::size_of::<i32>() as i32);
    }
}
#[cfg(not(windows))]
fn tune_recv_buf(_s: &TcpStream) {}

fn do_backup_all(
    tn: &mut Telnet,
    ip: &str,
    dir: &PathBuf,
    parts: &[(u32, String, u64)],
    tools_data: &[u8],
    keep_tmp: bool,
    log: &dyn Fn(&str),
) -> io::Result<()> {
    log(&format!("备份目录: {}", dir.display()));
    inject_receiver(tn, log)?;
    push_file(tn, ip, "zxtools", tools_data, log)?;
    let mut manifest = String::new();
    let total_all: u64 = parts.iter().map(|(_, _, s)| *s).sum();
    let t_all = std::time::Instant::now();
    log(&format!("共 {} 个分区，合计 {:.1} MiB，开始下载 ...", parts.len(), total_all as f64 / 1048576.0));
    for (idx, name, size) in parts {
        let safe = name.replace(' ', "_");
        let fname = format!("mtd{idx}-{safe}.bin");
        log(&format!("下载 mtd{idx} {name}（{} 字节）-> {fname} ...", size));
        let t0 = std::time::Instant::now();
        // 优先用 /dev/mtdN（字符设备，厂商内核 mtdchar 读比 mtdblock 的 4KB 分页快很多，
        // 与 Web 备份路径一致）；设备没有 mtdchar 时再退回 /dev/mtdblockN。
        let _ = tn.exec(&format!("killall zxtools 2>/dev/null || true; ( f=/dev/mtd{idx}; [ -r $f ] || f=/dev/mtdblock{idx}; /tmp/zxtools stream-out --port 18090 --file $f </dev/null >/dev/null 2>&1 & )"), 8000);
        let mut stream = None;
        for _ in 0..50 {
            if let Ok(s) = TcpStream::connect(format!("{ip}:18090")) { stream = Some(s); break; }
            thread::sleep(Duration::from_millis(100));
        }
        let mut stream = stream.ok_or_else(|| io::Error::new(io::ErrorKind::Other, format!("连接下载端口失败 mtd{idx}")))?;
        stream.set_read_timeout(Some(Duration::from_secs(120)))?;
        tune_recv_buf(&stream);
        let mut f = BufWriter::new(File::create(dir.join(&fname))?);
        let mut buf = vec![0u8; 1024 * 1024];
        let mut total = 0u64;
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 { break; }
            f.write_all(&buf[..n])?;
            total += n as u64;
        }
        f.flush()?;
        if total != *size {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("mtd{idx} 备份大小不符：收到 {total}，分区 {size}")));
        }
        let dt = t0.elapsed().as_secs_f64().max(0.001);
        log(&format!("  [OK] {fname} ({total} 字节, {:.1} MB/s, {:.1}s)", total as f64 / 1048576.0 / dt, dt));
        manifest.push_str(&format!("{fname}  {size}\n"));
    }
    std::fs::write(dir.join("backup.txt"), format!("backup {}\n{}", local_stamp(), manifest))?;
    if !keep_tmp {
        let _ = tn.exec("rm -f /tmp/zxtools /tmp/zx_recv /upgtempfile/zx_recv; killall zxtools 2>/dev/null || true", 8000);
    } else {
        let _ = tn.exec("killall zxtools 2>/dev/null || true", 8000);
    }
    let dt_all = t_all.elapsed().as_secs_f64().max(0.001);
    log(&format!("[备份完成] 所有分区已保存到 {}（{:.1} MiB, 平均 {:.1} MB/s, {:.1}s）", dir.display(), total_all as f64 / 1048576.0, total_all as f64 / 1048576.0 / dt_all, dt_all));
    Ok(())
}

fn model_by_profile(id: &str) -> Option<&'static WinModel> {
    MODELS.iter().find(|m| m.profile == id)
}

fn parse_zxtools_profile(out: &str) -> Option<String> {
    for l in out.lines() {
        let t = l.trim();
        if let Some(rest) = t.strip_prefix("profile ") {
            if let Some((id, _)) = rest.split_once(" - ") {
                let id = id.trim();
                if !id.is_empty() { return Some(id.to_string()); }
            }
        }
    }
    None
}

fn default_priv_passwords() -> Vec<&'static str> {
    let mut v = Vec::new();
    for m in MODELS {
        if !m.priv_pass.is_empty() && !v.contains(&m.priv_pass) { v.push(m.priv_pass); }
    }
    v
}

/// 提权：优先用初步识别机型的 su 密码；未识别（例如原厂 SKD848 的
/// devicetree model 是 "ZTE 131G"）则尝试机型表里登记的 su 密码。
fn ensure_root(tn: &mut Telnet, root_now: bool, model: Option<&WinModel>, log: &dyn Fn(&str)) -> io::Result<()> {
    if root_now { return Ok(()); }
    let mut cand: Vec<&'static str> = Vec::new();
    if let Some(m) = model {
        if !m.priv_pass.is_empty() { cand.push(m.priv_pass); }
    }
    for p in default_priv_passwords() {
        if !cand.contains(&p) { cand.push(p); }
    }
    if cand.is_empty() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "当前为非特权模式，但机型表中没有可用的 su 密码"));
    }
    let mut last_err = None;
    for p in cand {
        match tn.escalate(p, log) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "su 提权失败")))
}

/// 上传 zxtools 并用设备内 `model` 子命令做权威识别：
/// parameter tags 型号优先，失败再读 Linux 设备名（与工具自身逻辑一致）。
fn device_identify(
    tn: &mut Telnet,
    ip: &str,
    tools_data: &[u8],
    log: &dyn Fn(&str),
) -> io::Result<&'static WinModel> {
    inject_receiver(tn, log)?;
    push_file(tn, ip, "zxtools", tools_data, log)?;
    let (out, _) = tn.exec("chmod 755 /tmp/zxtools && /tmp/zxtools model", 20000)?;
    for l in out.lines() {
        if !l.trim().is_empty() { log(&format!("  {}", l.trim_end())); }
    }
    let pid = parse_zxtools_profile(&out).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "设备内机型识别失败：zxtools model 未返回 profile")
    })?;
    model_by_profile(&pid).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, format!("设备机型未适配（profile {}），已支持：{}", pid, model_names()))
    })
}

fn run_backup(hwnd: HWND, ip: &str, port: u16, user: &str, pass: &str) -> io::Result<()> {
    let log = |s: &str| unsafe { ui_log(hwnd, s) };
    log("========================================");
    log("zx27913x-uboot2 一键备份分区");
    log(&format!("目标 {ip}:{port}  用户 {user}"));
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "无法获取程序所在目录"))?;
    let tools = find_file(&exe_dir, &["zx27913x-uboot-tools", "zx27913x-uboot-tools.bin", "zx27913x-uboot-tools-linux-aarch64"])
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "同目录缺少 Linux 二进制 zx27913x-uboot-tools"))?;
    let tools_data = std::fs::read(&tools)?;

    let mut tn = Telnet::connect(ip, port).map_err(|e| io::Error::new(e.kind(), format!("连接 Telnet 失败: {e}")))?;
    log("[1/4] 已连接 Telnet，登录 ...");
    let login_txt = tn.login(user, pass)?;
    let root_now = tn.prompt_is_root() || login_txt.trim_end().ends_with('#');
    log(if root_now { "登录成功，已是特权模式（root）。" } else { "登录成功，当前为非特权模式（普通用户）。" });
    log("[2/4] 读取设备信息 ...");
    let probe_cmd = "cat /proc/mtd; echo ===CMD===; cat /proc/cmdline 2>/dev/null; echo ===MODEL===; cat /sys/firmware/devicetree/base/model 2>/dev/null; cat /tmp/sysinfo/model 2>/dev/null; echo; uname -a";
    let (probe, _rc) = tn.exec(probe_cmd, 12000)?;
    let parts = parse_mtd(&probe);
    for l in probe.lines() {
        let t = l.trim_end();
        if !t.is_empty() { log(&format!("  {t}")); }
    }
    let prelim = detect_model(&probe, &parts);
    ensure_root(&mut tn, root_now, prelim, &log)?;
    log("[3/4] 上传工具并由设备读取机型（parameter tags 优先）...");
    let model = device_identify(&mut tn, ip, &tools_data, &log)?;
    log(&format!("识别机型: {} → profile {}", model.title, model.profile));
    log("[4/4] 下载全部分区 ...");
    let dir = backup_dir_for(&exe_dir, model)?;
    do_backup_all(&mut tn, ip, &dir, &parts, &tools_data, false, &log)?;
    Ok(())
}

fn run_flash(hwnd: HWND, ip: &str, port: u16, user: &str, pass: &str, do_backup: bool) -> io::Result<()> {
    let log = |s: &str| unsafe { ui_log(hwnd, s) };
    log("========================================");
    log("zx27913x-uboot2 一键刷机助手");
    log(&format!("目标 {ip}:{port}  用户 {user}"));
    let _ = ip; let _ = port;
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "无法获取程序所在目录"))?;
    let tools = find_file(&dir, &["zx27913x-uboot-tools", "zx27913x-uboot-tools.bin", "zx27913x-uboot-tools-linux-aarch64"])
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "同目录缺少 Linux 二进制 zx27913x-uboot-tools"))?;
    log(&format!("辅助程序: {}", tools.display()));

    let mut tn = Telnet::connect(ip, port).map_err(|e| io::Error::new(e.kind(), format!("连接 Telnet 失败: {e}")))?;
    log("[1/5] 已连接 Telnet，登录 ...");
    let login_txt = tn.login(user, pass)?;
    let root_now = tn.prompt_is_root() || login_txt.trim_end().ends_with('#');
    log(if root_now { "登录成功，已是特权模式（root）。" } else { "登录成功，当前为非特权模式（普通用户）。" });

    log("[2/5] 读取设备信息 ...");
    let probe_cmd = "cat /proc/mtd; echo ===CMD===; cat /proc/cmdline 2>/dev/null; echo ===MODEL===; cat /sys/firmware/devicetree/base/model 2>/dev/null; cat /tmp/sysinfo/model 2>/dev/null; echo; uname -a";
    let (probe, _rc) = tn.exec(probe_cmd, 12000)?;
    let parts = parse_mtd(&probe);
    for l in probe.lines() {
        let t = l.trim_end();
        if !t.is_empty() { log(&format!("  {t}")); }
    }
    let prelim = detect_model(&probe, &parts);
    ensure_root(&mut tn, root_now, prelim, &log)?;

    log("[3/5] 上传 Linux 工具并由设备读取机型（parameter tags 优先）...");
    let tools_data = std::fs::read(&tools)?;
    let model = device_identify(&mut tn, ip, &tools_data, &log)?;
    let profile = model.profile;
    let model_name = model.title;
    log(&format!("确认机型: {model_name} → profile {profile}"));

    let loader = find_file(&dir, model.loader_files)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("同目录缺少 {model_name} 的 zx27913x-uboot2 loader 固件（候选：{}）", model.loader_files.join(", "))))?;
    log(&format!("loader 固件: {}", loader.display()));
    let loader_data = std::fs::read(&loader)?;

    if do_backup {
        log("[3/5] 先备份设备全部分区 ...");
        let bdir = backup_dir_for(&dir, model)?;
        do_backup_all(&mut tn, ip, &bdir, &parts, &tools_data, true, &log)?;
        log("[4/5] 备份完成，继续上传 loader 固件 ...");
    } else {
        log("[4/5] 上传 loader 固件 ...");
    }
    push_file(&mut tn, ip, "zxloader", &loader_data, &log)?;

    log("[5/5] 执行刷入（flash-uboot）...");
    let cmd = format!("chmod 755 /tmp/zxtools && /tmp/zxtools flash-uboot --profile {profile} --image /tmp/zxloader --confirm FLASH");
    let (out, rc) = tn.exec(&cmd, 300_000)?;
    for l in out.lines() { if !l.trim().is_empty() { log(&format!("  {l}")); } }
    if rc != 0 {
        return Err(io::Error::new(io::ErrorKind::Other, format!("刷入失败（退出码 {rc}），未重启设备")));
    }
    let _ = tn.exec("sync; rm -f /tmp/zxtools /tmp/zxloader /tmp/zx_recv /upgtempfile/zx_recv", 8000);
    log("刷入成功，正在重启设备 ...");
    let _ = tn.write_line("reboot");
    thread::sleep(Duration::from_millis(1200));
    log("[完成] 已提交重启。重启后由 zx27913x-uboot2 loader 接管。");
    let _ = hwnd;
    Ok(())
}

fn main() {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_name = wide("ZxUboot2WinHelper");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: wnd_proc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), 32512 as *const u16),
            hbrBackground: (5 + 1) as *mut c_void, // COLOR_WINDOW+1
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);
        let title = wide("zx27913x-uboot2 Windows 刷机助手");
        let hwnd = CreateWindowExW(0, cls_name.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW,
                                   100, 80, 800, 620, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null_mut());
        let yahei = wide("Microsoft YaHei UI");
        let font = CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, yahei.as_ptr());

        let _ = mk_control("STATIC", "IP", 0, 15, 18, 30, 22, hwnd, 0, font);
        let _ = mk_control("EDIT", "192.168.1.1", WS_BORDER | ES_AUTOHSCROLL, 48, 14, 175, 26, hwnd, ID_IP, font);
        let _ = mk_control("STATIC", "端口", 0, 235, 18, 36, 22, hwnd, 0, font);
        let _ = mk_control("EDIT", "23", WS_BORDER | ES_AUTOHSCROLL, 276, 14, 60, 26, hwnd, ID_PORT, font);
        let _ = mk_control("STATIC", "用户名", 0, 350, 18, 52, 22, hwnd, 0, font);
        let _ = mk_control("EDIT", "root", WS_BORDER | ES_AUTOHSCROLL, 408, 14, 100, 26, hwnd, ID_USER, font);
        let _ = mk_control("STATIC", "密码", 0, 520, 18, 40, 22, hwnd, 0, font);
        let _ = mk_control("EDIT", "Zte521", WS_BORDER | ES_AUTOHSCROLL, 566, 14, 170, 26, hwnd, ID_PASS, font);
        let _ = mk_control("BUTTON", "一键刷入zx27913x-uboot2引导", BS_PUSHBUTTON | WS_TABSTOP, 15, 52, 280, 36, hwnd, ID_BTN, font);
        let _ = mk_control("BUTTON", "一键备份分区", BS_PUSHBUTTON | WS_TABSTOP, 305, 52, 180, 36, hwnd, ID_BTN_BACK, font);
        let _ = mk_control("EDIT", "", WS_BORDER | WS_VSCROLL | ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY,
                           15, 102, 750, 460, hwnd, ID_STATUS, font);
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !font.is_null() { DeleteObject(font as *mut c_void); }
    }
}
