//! The Windows side: the screen, the wallpaper and the scheduled task.

use crate::{config::Schedule, render::{Area, Screen}};
use std::{
    fs,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::RECT,
    System::{Console::*, Registry::*},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

const TASK: &str = "Stockpaper";
const DESKTOP: &str = "Control Panel\\Desktop";
const STYLES: [&str; 2] = ["WallpaperStyle", "TileWallpaper"];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn unwide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

/// Built without a console (so the scheduled run doesn't flash one); this
/// borrows the terminal's when started from one.
pub fn attach_console() {
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

pub fn home() -> Result<PathBuf, String> {
    let base = std::env::var("LOCALAPPDATA").map_err(|_| "LOCALAPPDATA isn't set")?;
    Ok(Path::new(&base).join("Stockpaper"))
}

pub fn screen() -> Screen {
    unsafe {
        // or Windows reports a scaled-down size on high-DPI screens
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let mut r: RECT = std::mem::zeroed();
        if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as _, 0) == 0 {
            r = RECT { left: 0, top: 0, right: w, bottom: h };
        }
        Screen {
            width: w as u32,
            height: h as u32,
            work: Area { x: r.left as f32, y: r.top as f32, w: (r.right - r.left) as f32, h: (r.bottom - r.top) as f32 },
            scale: GetDpiForSystem() as f32 / 96.0,
        }
    }
}

fn read_style(name: &str) -> String {
    let mut buf = [0u16; 64];
    let mut size = size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, wide(DESKTOP).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr() as _, &mut size);
    }
    unwide(&buf)
}

fn write_style(name: &str, value: &str) {
    let v = wide(value);
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, wide(DESKTOP).as_ptr(), wide(name).as_ptr(), REG_SZ, v.as_ptr() as _, (v.len() * 2) as u32);
    }
}

fn current_wallpaper() -> String {
    let mut buf = [0u16; 1024];
    unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, buf.as_mut_ptr() as _, 0) };
    unwide(&buf)
}

fn apply(path: &str) -> Result<(), String> {
    let ok = unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, wide(path).as_ptr() as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) };
    if ok == 0 { Err(format!("couldn't set the wallpaper: {}", std::io::Error::last_os_error())) } else { Ok(()) }
}

/// A new name each time: given the same path again, Windows goes on showing
/// the copy it made of the old image.
pub fn new_image(home: &Path) -> PathBuf {
    home.join(chrono::Local::now().format("wallpaper-%Y%m%d-%H%M%S.png").to_string())
}

fn is_ours(image: &str, home: &Path) -> bool {
    image.to_lowercase().starts_with(&home.join("wallpaper").to_string_lossy().to_lowercase())
}

/// Deletes the images of earlier updates.
fn remove_images(home: &Path, but: Option<&Path>) {
    for file in fs::read_dir(home).into_iter().flatten().flatten().map(|f| f.path()) {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if name.starts_with("wallpaper") && name.ends_with(".png") && Some(file.as_path()) != but {
            let _ = fs::remove_file(file);
        }
    }
}

/// Sets the wallpaper, noting the one it replaces the first time.
pub fn set_wallpaper(file: &Path, home: &Path) -> Result<(), String> {
    let image = file.to_string_lossy();
    let saved = home.join("previous-wallpaper.txt");
    let now = current_wallpaper();
    if !saved.exists() && !is_ours(&now, home) {
        let lines = [now, read_style(STYLES[0]), read_style(STYLES[1])].join("\n");
        fs::write(&saved, lines).map_err(|e| format!("{}: {e}", saved.display()))?;
    }
    write_style(STYLES[0], "10"); // fill
    write_style(STYLES[1], "0");
    apply(&image)?;
    remove_images(home, Some(file));
    Ok(())
}

fn restore_wallpaper(home: &Path) -> Result<(), String> {
    let saved = home.join("previous-wallpaper.txt");
    let Ok(text) = fs::read_to_string(&saved) else { return Ok(()) };
    // Only if it's still ours: you may have picked another since.
    if is_ours(&current_wallpaper(), home) {
        let mut lines = text.split('\n');
        let path = lines.next().unwrap_or("");
        for name in STYLES {
            write_style(name, lines.next().unwrap_or("0"));
        }
        apply(path)?;
        remove_images(home, None);
    }
    fs::remove_file(&saved).map_err(|e| e.to_string())
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new("schtasks.exe").args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err(format!("Task Scheduler: {}", String::from_utf8_lossy(&out.stderr).trim()))
}

/// The parts of the task that say when, as Task Scheduler gives them back.
fn timing(schedule: &Schedule) -> [String; 2] {
    [
        format!("<Interval>P{}D</Interval>", schedule.every_days),
        format!("<StartBoundary>2026-01-01T{}</StartBoundary>", schedule.at.format("%H:%M:%S")),
    ]
}

fn task_xml(exe: &str, user: &str, schedule: &Schedule) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (esc(exe), esc(user));
    let [interval, start] = timing(schedule);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Redraws the portfolio wallpaper at logon and {schedule}.</Description></RegistrationInfo>
  <Triggers>
    <TimeTrigger>
      <Repetition>{interval}</Repetition>
      {start}
    </TimeTrigger>
    <LogonTrigger><UserId>{user}</UserId><Delay>PT20S</Delay></LogonTrigger>
  </Triggers>
  <Principals><Principal id="Author">
    <UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel>
  </Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT15M</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>update</Arguments></Exec></Actions>
</Task>"#
    )
}

/// Copies the program into place and schedules it.
pub fn install(home: &Path, schedule: &Schedule) -> Result<(), String> {
    let exe = home.join("stockpaper.exe");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if !me.to_string_lossy().eq_ignore_ascii_case(&exe.to_string_lossy()) {
        fs::copy(&me, &exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    }
    let var = |n: &str| std::env::var(n).map_err(|_| format!("{n} isn't set"));
    let user = format!("{}\\{}", var("USERDOMAIN")?, var("USERNAME")?);
    let xml = home.join("task.xml");
    let text = task_xml(&exe.to_string_lossy(), &user, schedule);
    let bytes: Vec<u8> = [0xFEFF].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    fs::File::create(&xml).and_then(|mut f| f.write_all(&bytes)).map_err(|e| e.to_string())?;
    let made = schtasks(&["/Create", "/F", "/TN", TASK, "/XML", &xml.to_string_lossy()]);
    let _ = fs::remove_file(&xml);
    made.map(|_| ())
}

/// Schedules it anew if it's installed at other times; whether it was.
pub fn reschedule(home: &Path, schedule: &Schedule) -> Result<bool, String> {
    let Ok(task) = schtasks(&["/Query", "/TN", TASK, "/XML"]) else { return Ok(false) };
    if timing(schedule).iter().all(|part| task.contains(part)) {
        return Ok(false);
    }
    install(home, schedule).map(|_| true)
}

pub fn uninstall(home: &Path) -> Result<(), String> {
    let removed = if schtasks(&["/Query", "/TN", TASK]).is_ok() { schtasks(&["/Delete", "/F", "/TN", TASK]).map(|_| ()) } else { Ok(()) };
    restore_wallpaper(home)?;
    removed
}
