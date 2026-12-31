//! Quattro Desktop exposes its controls through Flutter's Windows accessibility tree.
//! Keep the client in charge of credentials, tunnel lifecycle and server selection.
use crate::jobs::{Link, Msg};
use smooth_platform::util;
use std::time::{Duration, Instant};
use windows::core::{w, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const EXE: &str = r"D:\Soft\Quattro VPN\quattro_vpn.exe";

struct Control {
    el: IUIAutomationElement,
    name: String,
}

fn client() -> Result<HWND> {
    unsafe {
        let window = FindWindowW(None, w!("Quattro VPN"))?;
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if !util::process_path(pid).is_some_and(|p| p.eq_ignore_ascii_case(EXE)) {
            return Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL));
        }
        Ok(window)
    }
}

pub fn hidden_client(h: isize) -> bool {
    h != 0 && client().is_ok_and(|w| w.0 as isize == h && unsafe { !IsWindowVisible(w).as_bool() || IsIconic(w).as_bool() })
}

fn controls() -> Result<Vec<Control>> {
    unsafe {
        let window = client()?;
        let u: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let child = FindWindowExW(Some(window), None, w!("FLUTTERVIEW"), None).unwrap_or(window);
        let root = u.ElementFromHandle(child)?;
        let cache = u.CreateCacheRequest()?;
        cache.AddProperty(UIA_NamePropertyId)?;
        cache.AddProperty(UIA_ControlTypePropertyId)?;
        let all = root.FindAllBuildCache(TreeScope_Descendants, &u.CreateTrueCondition()?, &cache)?;
        let mut controls = vec![];
        for i in 0..all.Length()? {
            let el = all.GetElement(i)?;
            let name = el.CachedName()?.to_string();
            if !name.is_empty() || el.CachedControlType()? == UIA_ButtonControlTypeId {
                controls.push(Control { el, name });
            }
        }
        Ok(controls)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Server {
    pub name: String,
    pub ping: Option<u32>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub connected: Option<bool>,
    pub current: String,
    pub elapsed: Option<u64>,
    pub servers: Vec<Server>,
    pub error: Option<&'static str>,
}
#[derive(Default)]
pub struct Widget {
    pub data: Snapshot,
    pub sort: bool,
    ping_started: Option<Instant>,
    pub busy: bool,
    pub changing: bool,
    pub pending: Option<Command>,
    timer: Option<(u64, Instant)>,
}

impl Widget {
    pub fn pinging(&self) -> bool {
        self.ping_started.is_some()
    }

    // Hidden Flutter windows can keep reporting the last painted timestamp.
    pub fn update(&mut self, mut data: Snapshot, now: Instant) -> bool {
        if let (Some(true), Some(seconds)) = (data.connected, data.elapsed) {
            if self.data.current != data.current || self.timer.map(|t| t.0) != Some(seconds) {
                self.timer = Some((seconds, now));
            }
            if let Some((base, at)) = self.timer {
                data.elapsed = Some(base + now.duration_since(at).as_secs());
            }
        } else {
            self.timer = None;
        }
        let finished = self
            .ping_started
            .is_some_and(|start| now.duration_since(start) >= Duration::from_secs(4) || data.error.is_some() || !data.servers.is_empty() && data.servers.iter().all(|s| s.ping.is_some()));
        if finished {
            self.ping_started = None;
        }
        let changed = finished || self.data != data;
        self.data = data;
        changed
    }
}
#[derive(Clone, Debug)]
pub enum Command {
    Read,
    Favorites,
    Power(bool),
    Select(String),
    Sort,
}

fn power(name: &str) -> Option<bool> {
    match name {
        "Отключить VPN" | "Disconnect VPN" => Some(true),
        "Подключить VPN" | "Connect VPN" | "Включить VPN" => Some(false),
        _ => None,
    }
}
fn seconds(s: &str) -> Option<u64> {
    let mut parts = s.split(':');
    let h = parts.next()?.parse::<u32>().ok()?;
    let m = parts.next()?.parse::<u8>().ok()?;
    let s = parts.next()?.parse::<u8>().ok()?;
    (parts.next().is_none() && m < 60 && s < 60).then_some(h as u64 * 3600 + m as u64 * 60 + s as u64)
}

fn parse(names: &[&str]) -> Snapshot {
    let mut data = Snapshot::default();
    let Some(end) = names.iter().position(|s| *s == "Quattro VPN") else { return data };
    let (list, panel) = names.split_at(end);
    data.connected = panel.iter().find_map(|s| power(s));
    data.elapsed = panel.iter().find_map(|s| seconds(s));
    // A server is followed by its latency button. The right pane repeats the selected server.
    let mut rows = false;
    for pair in list.windows(2) {
        if matches!(pair[0], "Поиск" | "Search") {
            rows = true;
            continue;
        }
        if !rows || pair[0].is_empty() || pair[0].starts_with("Автовыбор") || pair[0].starts_with("Auto") {
            continue;
        }
        let ping = pair[1].strip_suffix("мс").or_else(|| pair[1].strip_suffix("ms")).and_then(|n| n.trim().parse::<u32>().ok());
        if ping.is_some()
            || (pair[1].is_empty() && (pair[0].contains('|') || pair[0].contains('⭐') || pair[0].contains("LTE")))
            || matches!(pair[1], "—" | "--" | "Timeout" | "Таймаут" | "Проверить пинг" | "Check ping")
        {
            data.servers.push(Server { name: pair[0].to_owned(), ping });
        }
    }
    if let Some(selected) = panel.windows(2).find(|p| p[0].starts_with("Проверить пинг") || p[0].starts_with("Check ping")) {
        data.current = selected[1].into();
    } else if let Some(selected) = panel.iter().rev().find(|n| data.servers.iter().any(|s| s.name == **n)) {
        data.current = selected.to_string();
    }
    data
}

fn read(all: &[Control]) -> Snapshot {
    let mut data = parse(&all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>());
    if !favorites_active() {
        data.servers.clear();
    }
    data
}

fn invoke(c: &Control) -> Result<()> {
    unsafe { c.el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?.Invoke() }
}

// Quattro exposes tabs as buttons without selection state. Only label rows as
// favourites if the client's saved tab confirms it.
fn favorites_active() -> bool {
    std::env::var_os("APPDATA")
        .map(|dir| std::path::PathBuf::from(dir).join(r"ru.quattrocloud\Quattro VPN\shared_preferences.json"))
        .and_then(util::read)
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .is_some_and(|p| p["flutter.lastSelectedServerFolderId"] == "__favorites__")
}

// Only the toolbar above the search box checks the whole tab. The status
// panel exposes another identically named button for the active tunnel.
fn ping_button<'a>(names: impl Iterator<Item = &'a str>) -> Option<usize> {
    let mut ping = None;
    for (i, name) in names.enumerate() {
        match name {
            "Проверить пинг" | "Check ping" => ping = Some(i),
            "Поиск" | "Search" => return ping,
            "Quattro VPN" => break,
            _ => {}
        }
    }
    None
}

fn perform(cmd: &Command) -> Result<Snapshot> {
    let mut all = controls()?;
    if matches!(cmd, Command::Favorites) && !favorites_active() {
        if let Some(tab) = all.iter().find(|c| matches!(c.name.as_str(), "Избранное" | "Favorites" | "Favourites")) {
            invoke(tab)?;
            std::thread::sleep(Duration::from_millis(270));
            all = controls()?;
        }
    }
    let mut data = read(&all);
    if matches!(cmd, Command::Favorites) {
        if favorites_active() {
            let button = ping_button(all.iter().map(|c| c.name.as_str()));
            if button.is_some_and(|i| invoke(&all[i]).is_ok()) {
                // Flutter updates its accessibility tree asynchronously.
                std::thread::sleep(Duration::from_millis(250));
                return Ok(read(&controls()?));
            }
            data.error = Some("Пинг недоступен");
        }
        return Ok(data);
    }
    let target = match cmd {
        Command::Power(on) if data.connected == Some(!on) => all.iter().find(|c| power(&c.name) == Some(!on)),
        Command::Select(name) if data.current != *name && data.servers.iter().filter(|s| s.name == *name).count() == 1 => all.iter().take_while(|c| c.name != "Quattro VPN").find(|c| c.name == *name),
        Command::Select(name) if data.current != *name => {
            data.error = Some("Обновите список в Quattro");
            return Ok(data);
        }
        _ => None,
    };
    if let Some(button) = target {
        invoke(button)?;
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(400));
            data = read(&controls()?);
            match cmd {
                Command::Power(on) if data.connected == Some(*on) => return Ok(data),
                Command::Select(name) if data.current == *name => return Ok(data),
                _ => {}
            }
        }
        data.error = Some("Проверьте состояние в Quattro");
    }
    Ok(data)
}

pub fn request(link: &Link, widget: &mut Widget, cmd: Command) {
    if matches!(cmd, Command::Sort) {
        widget.sort = !widget.sort;
        return;
    }
    if widget.changing {
        return;
    }
    if widget.busy {
        if !matches!(cmd, Command::Read) && widget.pending.is_none() {
            widget.pending = Some(cmd);
        }
        return;
    }
    if matches!(cmd, Command::Favorites) {
        widget.ping_started = Some(Instant::now());
        for server in &mut widget.data.servers {
            server.ping = None;
        }
    }
    widget.busy = true;
    widget.changing = matches!(cmd, Command::Power(_) | Command::Select(_));
    let link = link.clone();
    util::thread("quattro", move || {
        let data = perform(&cmd).unwrap_or_else(|_| Snapshot { error: Some("Откройте Quattro VPN"), ..Default::default() });
        link.send(Msg::Quattro(data));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "runs the native ping check on Quattro Desktop's Favorites tab"]
    fn quattro_favorites_ping() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        let before = perform(&Command::Read).unwrap();
        assert!(favorites_active());
        let mut data = perform(&Command::Favorites).unwrap();
        assert!(data.error.is_none());
        for _ in 0..10 {
            if !data.servers.is_empty() && data.servers.iter().all(|s| s.ping.is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
            data = perform(&Command::Read).unwrap();
        }
        assert_eq!((data.connected, &data.current), (before.connected, &before.current));
        let answered = data.servers.iter().filter(|s| s.ping.is_some()).count();
        println!("Replies: {answered}/{}", data.servers.len());
        assert!(answered > 0);
    }

    #[test]
    fn quattro_ping_toolbar() {
        assert_eq!(ping_button(["Проверить пинг", "Поиск", "Проверить пинг"].into_iter()), Some(0));
        assert_eq!(ping_button(["Favorites", "Check ping", "Search"].into_iter()), Some(1));
        assert_eq!(ping_button(["Поиск", "Quattro VPN", "Проверить пинг"].into_iter()), None);
        assert_eq!(ping_button(["Check ping"].into_iter()), None);
    }

    #[test]
    fn quattro_ping_timeout() {
        let now = Instant::now();
        let mut widget = Widget { ping_started: Some(now), ..Default::default() };
        let mut data = Snapshot { servers: vec![Server::default()], ..Default::default() };
        widget.update(data.clone(), now);
        assert!(widget.pinging());
        assert!(widget.update(data.clone(), now + Duration::from_secs(4)));
        assert!(!widget.pinging());
        widget.ping_started = Some(now);
        data.servers[0].ping = Some(30);
        assert!(widget.update(data, now));
        assert!(!widget.pinging());
    }

    #[test]
    #[ignore = "requires Quattro Desktop on the servers page"]
    fn quattro_desktop() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        let data = perform(&Command::Read).unwrap();
        println!("state={:?} current={} rows={} elapsed={:?}", data.connected, !data.current.is_empty(), data.servers.len(), data.elapsed);
        assert!(data.connected.is_some() && !data.servers.is_empty());
    }
    #[test]
    fn quattro_tray_clock() {
        let mut widget = Widget::default();
        let now = Instant::now();
        let mut data = Snapshot { connected: Some(true), elapsed: Some(33), ..Default::default() };
        widget.update(data.clone(), now);
        widget.update(data.clone(), now + Duration::from_secs(8));
        assert_eq!(widget.data.elapsed, Some(41));
        data.current = "LV".into();
        widget.update(data, now + Duration::from_secs(9));
        assert_eq!(widget.data.elapsed, Some(33));
    }
    #[test]
    fn quattro_server_rows() {
        let sample = ["Избранное", "Поиск", "Автовыбор При сбое", "32 мс", "Финляндия #2", "35 мс", "Латвия", "43 мс", "Quattro VPN", "03:04:05", "Отключить VPN", "Проверить пинг\n43 мс", "Латвия"];
        let data = parse(&sample);
        assert_eq!(data.connected, Some(true));
        assert_eq!(data.elapsed, Some(11045));
        assert_eq!(data.servers.len(), 2);
        assert_eq!(data.servers[0].ping, Some(35));
        assert_eq!(data.current, "Латвия");
        assert_eq!(power("Подключить VPN"), Some(false));
        assert_eq!(parse(&["Настройки"]).connected, None);
    }
}
