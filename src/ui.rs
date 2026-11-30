//! Native tray and on-demand, DPI-aware Windows dialogs.
use crate::automation::Scenario;
use crate::domain::{Phase, Target, View, format_time};
use crate::engine::{Command, Controller};
use crate::{VERSION, wide};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::{
    ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, LIM_SMALL, LoadIconMetric,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WM_TRAY: u32 = WM_APP + 1;
const WM_OPEN_MENU: u32 = WM_APP + 2;
const ID_SELECT: usize = 101;
const ID_CANCEL: usize = 102;
const ID_CHECK: usize = 103;
const ID_DETAILS: usize = 104;
const ID_LOG: usize = 105;
const ID_FOLDER: usize = 106;
const ID_EXIT: usize = 107;
const ID_REFRESH: usize = 108;
const ID_ARM: usize = 109;
const ID_CLOSE: usize = 110;
const ID_LIST: usize = 111;
const ID_TEXT: usize = 112;
const ID_HINT: usize = 113;

fn class(development: bool) -> &'static str {
    if development {
        "CodexResumer.Development"
    } else {
        "CodexResumer"
    }
}

pub fn message(owner: Option<HWND>, text: &str, error: bool) {
    let text = wide(text);
    unsafe {
        MessageBoxW(
            owner,
            PCWSTR(text.as_ptr()),
            w!("CodexResumer"),
            MB_OK
                | if error {
                    MB_ICONERROR
                } else {
                    MB_ICONINFORMATION
                },
        );
    }
}

pub struct Instance(HANDLE);
impl Instance {
    pub fn acquire(development: bool) -> Result<Self, String> {
        let name = wide(&format!("Local\\{}", class(development)));
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }
            .map_err(|e| e.to_string())?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let _ = unsafe { CloseHandle(handle) };
            return Err("CodexResumer is already running. Look for the <C> tray icon.".into());
        }
        Ok(Self(handle))
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn exit_running(development: bool) -> Result<(), String> {
    let name = wide(class(development));
    unsafe {
        let Ok(window) = FindWindowW(PCWSTR(name.as_ptr()), PCWSTR::null()) else {
            return Ok(());
        };
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).map_err(|e| e.to_string())?;
        let result = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        let wait = if result.is_ok() {
            WaitForSingleObject(process, 15000)
        } else {
            WAIT_FAILED
        };
        let _ = CloseHandle(process);
        result.map_err(|e| e.to_string())?;
        if wait != WAIT_OBJECT_0 {
            return Err("Running instance did not exit within 15 seconds".into());
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Chooser,
    Details,
}

struct Form {
    kind: Kind,
    dpi: u32,
    font: HFONT,
    targets: Vec<Target>,
    text: String,
}

struct App {
    root: HWND,
    controller: Controller,
    home: PathBuf,
    development: bool,
    preview_dpi: Option<u32>,
    icons: [HICON; 3],
    taskbar_created: u32,
    forms: RefCell<HashMap<isize, Form>>,
    chooser: Cell<HWND>,
    details: Cell<HWND>,
    tray_present: Cell<bool>,
    tray_signature: RefCell<String>,
}

thread_local! { static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) }; }
fn app() -> Option<Rc<App>> {
    APP.with(|a| a.borrow().clone())
}
fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).unwrap_or_default().into() }
}
fn title(development: bool) -> String {
    if development {
        format!("{VERSION} — Development — Offline")
    } else {
        VERSION.into()
    }
}
fn menu_label(text: &str) -> String {
    text.replace('&', "&&")
        .replace(['\r', '\n', '\t'], " ")
        .chars()
        .take(100)
        .collect()
}
fn icon_index(view: &View) -> usize {
    match view.phase {
        Phase::Idle => 0,
        Phase::Monitoring => 1,
        Phase::Waiting | Phase::Submitting => 2,
    }
}

impl App {
    fn tray_data(&self, view: &View) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.root,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.icons[icon_index(view)],
            ..Default::default()
        };
        let text = format!("{}: {}", title(self.development), view.status);
        let mut units: Vec<u16> = text.encode_utf16().take(127).collect();
        if units.last().is_some_and(|u| (0xD800..=0xDBFF).contains(u)) {
            units.pop();
        }
        data.szTip[..units.len()].copy_from_slice(&units);
        data
    }
    fn refresh_tray(&self) {
        let view = self.controller.snapshot();
        let signature = format!("{}:{}", icon_index(&view), view.status);
        if !self.tray_present.get() || *self.tray_signature.borrow() != signature {
            let operation = if self.tray_present.get() {
                NIM_MODIFY
            } else {
                NIM_ADD
            };
            let ok = unsafe { Shell_NotifyIconW(operation, &self.tray_data(&view)) }.as_bool();
            if ok {
                self.tray_present.set(true);
                *self.tray_signature.borrow_mut() = signature;
            }
        }
    }
    fn show_menu(&self) {
        let view = self.controller.snapshot();
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let add = |id: usize, text: &str, enabled: bool| {
                let text = wide(text);
                let _ = AppendMenuW(
                    menu,
                    MF_STRING
                        | if enabled {
                            MENU_ITEM_FLAGS(0)
                        } else {
                            MF_GRAYED
                        },
                    id,
                    PCWSTR(text.as_ptr()),
                );
            };
            add(0, &title(self.development), false);
            add(0, &format!("Status: {}", menu_label(&view.status)), false);
            if let Some(target) = &view.target {
                add(0, &format!("Chat: {}", menu_label(target.label())), false);
            }
            if let Some(at) = view.resume_at.filter(|_| view.armed()) {
                add(
                    0,
                    &format!(
                        "Resume: {}",
                        at.with_timezone(&chrono::Local).format("%a %H:%M:%S")
                    ),
                    false,
                );
            }
            if let Some(at) = view.last_check {
                add(
                    0,
                    &format!(
                        "Last check: {}",
                        at.with_timezone(&chrono::Local).format("%H:%M:%S")
                    ),
                    false,
                );
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(
                ID_SELECT,
                "Select chat and arm…",
                !view.armed() && !view.scanning,
            );
            add(ID_CANCEL, "Cancel monitoring", view.armed());
            add(
                ID_CHECK,
                "Check now",
                view.armed() && view.phase != Phase::Submitting && !view.scanning,
            );
            add(ID_DETAILS, "Details…", true);
            if self.development
                && let Ok(submenu) = CreatePopupMenu()
            {
                for (i, name) in [
                    "Limit (resume after 8 seconds)",
                    "No limit (monitor indefinitely)",
                    "Unsent draft",
                    "Chat unavailable",
                    "Chat still running",
                    "Uncertain submission",
                ]
                .iter()
                .enumerate()
                {
                    let text = wide(name);
                    let _ = AppendMenuW(submenu, MF_STRING, 200 + i, PCWSTR(text.as_ptr()));
                }
                let _ = AppendMenuW(menu, MF_POPUP, submenu.0 as usize, w!("Simulation"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(ID_LOG, "Open log", true);
            add(ID_FOLDER, "Open app folder", true);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            add(ID_EXIT, "Exit", true);
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            let _ = SetWindowPos(
                self.root,
                None,
                point.x,
                point.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = SetForegroundWindow(self.root);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                point.x,
                point.y,
                None,
                self.root,
                None,
            );
            let _ = PostMessageW(Some(self.root), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            self.command(command.0 as usize);
        }
    }
    fn command(&self, id: usize) {
        match id {
            ID_SELECT => {
                if !self.controller.snapshot().armed() {
                    self.controller.send(Command::Scan);
                    self.open_form(Kind::Chooser);
                }
            }
            ID_CANCEL => self.controller.cancel(),
            ID_CHECK => self.controller.send(Command::Check),
            ID_DETAILS => self.open_form(Kind::Details),
            ID_REFRESH => self.controller.send(Command::Scan),
            ID_ARM => {
                let hwnd = self.chooser.get();
                let selected =
                    unsafe { send(control(hwnd, ID_LIST), LB_GETCURSEL, WPARAM(0), LPARAM(0)) }.0;
                let target = self
                    .forms
                    .borrow()
                    .get(&(hwnd.0 as isize))
                    .and_then(|form| {
                        usize::try_from(selected)
                            .ok()
                            .and_then(|i| form.targets.get(i).cloned())
                    });
                if let Some(target) = target {
                    self.controller.arm(target);
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
            }
            ID_CLOSE => {
                let _ = unsafe { DestroyWindow(self.details.get()) };
            }
            ID_LOG | ID_FOLDER => {
                let path = if id == ID_LOG {
                    self.home.join("codexresumer.log")
                } else {
                    self.home.clone()
                };
                let path = wide(&path.to_string_lossy());
                let result = unsafe {
                    ShellExecuteW(
                        Some(self.root),
                        w!("open"),
                        PCWSTR(path.as_ptr()),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    )
                };
                if result.0 as isize <= 32 {
                    message(
                        Some(self.root),
                        "Could not open the selected file or folder.",
                        true,
                    );
                }
            }
            ID_EXIT => {
                self.controller.cancel();
                let _ = unsafe { DestroyWindow(self.root) };
            }
            200..=205 if self.development => self.controller.send(Command::Scenario(
                [
                    Scenario::Limit,
                    Scenario::NoLimit,
                    Scenario::Draft,
                    Scenario::Missing,
                    Scenario::Busy,
                    Scenario::Uncertain,
                ][id - 200],
            )),
            _ => {}
        }
    }
    fn open_form(&self, kind: Kind) {
        let existing = if kind == Kind::Chooser {
            self.chooser.get()
        } else {
            self.details.get()
        };
        if !existing.0.is_null() {
            let _ = unsafe { ShowWindow(existing, SW_SHOWNORMAL) };
            let _ = unsafe { SetForegroundWindow(existing) };
            return;
        }
        let dpi = self
            .preview_dpi
            .unwrap_or_else(|| unsafe { GetDpiForWindow(self.root) }.max(96));
        let scale = |n| n * dpi as i32 / 96;
        let suffix = if kind == Kind::Chooser {
            "Select chat and arm"
        } else {
            "Details"
        };
        let name = wide(&format!("{} — {suffix}", title(self.development)));
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_CONTROLPARENT,
                w!("CodexResumer.Form"),
                PCWSTR(name.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                scale(650),
                scale(430),
                None,
                None,
                Some(instance()),
                None,
            )
        };
        let hwnd = match hwnd {
            Ok(hwnd) => hwnd,
            Err(e) => {
                message(Some(self.root), &e.to_string(), true);
                return;
            }
        };
        if kind == Kind::Chooser {
            self.chooser.set(hwnd);
        } else {
            self.details.set(hwnd);
        }
        self.forms.borrow_mut().insert(
            hwnd.0 as isize,
            Form {
                kind,
                dpi,
                font: HFONT::default(),
                targets: vec![],
                text: String::new(),
            },
        );
        let create = |class: PCWSTR,
                      text: &str,
                      id: usize,
                      style: WINDOW_STYLE,
                      extended: WINDOW_EX_STYLE| {
            let text = wide(text);
            unsafe {
                CreateWindowExW(
                    extended,
                    class,
                    PCWSTR(text.as_ptr()),
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    Some(HMENU(id as *mut _)),
                    Some(instance()),
                    None,
                )
            }
            .ok()
        };
        if kind == Kind::Chooser {
            create(
                w!("STATIC"),
                "Choose the open Codex chat to monitor. It must remain open in that window. Monitoring continues until cancelled or one resume is attempted.",
                ID_HINT,
                WINDOW_STYLE(0),
                WINDOW_EX_STYLE(0),
            );
            create(
                w!("LISTBOX"),
                "",
                ID_LIST,
                WS_TABSTOP
                    | WS_VSCROLL
                    | WINDOW_STYLE(LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32),
                WS_EX_CLIENTEDGE,
            );
            create(
                w!("STATIC"),
                "Inspecting open chats…",
                ID_TEXT,
                WINDOW_STYLE(0),
                WINDOW_EX_STYLE(0),
            );
            create(
                w!("BUTTON"),
                "Refresh",
                ID_REFRESH,
                WS_TABSTOP,
                WINDOW_EX_STYLE(0),
            );
            create(
                w!("BUTTON"),
                "Arm selected chat",
                ID_ARM,
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                WINDOW_EX_STYLE(0),
            );
            create(
                w!("BUTTON"),
                "Cancel",
                IDCANCEL.0 as usize,
                WS_TABSTOP,
                WINDOW_EX_STYLE(0),
            );
        } else {
            create(
                w!("EDIT"),
                "",
                ID_TEXT,
                WS_TABSTOP
                    | WS_VSCROLL
                    | WINDOW_STYLE(
                        ES_MULTILINE as u32 | ES_READONLY as u32 | ES_AUTOVSCROLL as u32,
                    ),
                WS_EX_CLIENTEDGE,
            );
            create(
                w!("BUTTON"),
                "Select chat and arm…",
                ID_SELECT,
                WS_TABSTOP,
                WINDOW_EX_STYLE(0),
            );
            create(
                w!("BUTTON"),
                "Cancel monitoring",
                ID_CANCEL,
                WS_TABSTOP,
                WINDOW_EX_STYLE(0),
            );
            create(
                w!("BUTTON"),
                "Close",
                ID_CLOSE,
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                WINDOW_EX_STYLE(0),
            );
        }
        self.set_font(hwnd, dpi);
        self.layout(hwnd);
        self.refresh_form(hwnd);
        unsafe {
            let _ = SetTimer(Some(hwnd), 1, 500, None);
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd);
        }
        if self.development {
            crate::storage::Logger::new(&self.home).write(&format!(
                "Opened development dialog: handle={}, visible={}, dpi={dpi}",
                hwnd.0 as isize,
                unsafe { IsWindowVisible(hwnd) }.as_bool()
            ));
        }
    }
    fn set_font(&self, hwnd: HWND, dpi: u32) {
        let font = unsafe {
            CreateFontW(
                -(10 * dpi as i32 / 72),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                DEFAULT_PITCH.0 as u32,
                w!("Segoe UI"),
            )
        };
        let old = {
            let mut forms = self.forms.borrow_mut();
            let Some(form) = forms.get_mut(&(hwnd.0 as isize)) else {
                return;
            };
            form.dpi = dpi;
            std::mem::replace(&mut form.font, font)
        };
        for id in [
            ID_HINT,
            ID_TEXT,
            ID_LIST,
            ID_ARM,
            ID_REFRESH,
            ID_SELECT,
            ID_CANCEL,
            ID_CLOSE,
            IDCANCEL.0 as usize,
        ] {
            if let Ok(child) = unsafe { GetDlgItem(Some(hwnd), id as i32) } {
                unsafe {
                    send(child, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
                }
            }
        }
        if !old.0.is_null() {
            let _ = unsafe { DeleteObject(old.into()) };
        }
    }
    fn layout(&self, hwnd: HWND) {
        let Some((kind, dpi)) = self
            .forms
            .borrow()
            .get(&(hwnd.0 as isize))
            .map(|f| (f.kind, f.dpi))
        else {
            return;
        };
        let s = |n: i32| n * dpi as i32 / 96;
        let mut rect = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
            return;
        }
        let (w, h, gap) = (rect.right, rect.bottom, s(16));
        let place = |id: usize, x: i32, y: i32, width: i32, height: i32| {
            let _ = unsafe {
                SetWindowPos(
                    control(hwnd, id),
                    None,
                    x,
                    y,
                    width.max(1),
                    height.max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        };
        if kind == Kind::Chooser {
            place(ID_HINT, gap, gap, w - 2 * gap, s(64));
            place(ID_LIST, gap, s(88), w - 2 * gap, h - s(188));
            place(ID_TEXT, gap, h - s(90), w - 2 * gap, s(36));
            place(ID_REFRESH, gap, h - s(44), s(100), s(28));
            place(ID_ARM, w - gap - s(260), h - s(44), s(152), s(28));
            place(
                IDCANCEL.0 as usize,
                w - gap - s(100),
                h - s(44),
                s(100),
                s(28),
            );
        } else {
            place(ID_TEXT, gap, gap, w - 2 * gap, h - s(76));
            place(ID_SELECT, gap, h - s(44), s(180), s(28));
            place(ID_CANCEL, gap + s(188), h - s(44), s(160), s(28));
            place(ID_CLOSE, w - gap - s(100), h - s(44), s(100), s(28));
        }
    }
    fn refresh_form(&self, hwnd: HWND) {
        let view = self.controller.snapshot();
        let Some(kind) = self.forms.borrow().get(&(hwnd.0 as isize)).map(|f| f.kind) else {
            return;
        };
        if kind == Kind::Chooser {
            let changed = self
                .forms
                .borrow()
                .get(&(hwnd.0 as isize))
                .is_some_and(|f| f.targets != view.candidates);
            if changed {
                self.forms
                    .borrow_mut()
                    .get_mut(&(hwnd.0 as isize))
                    .unwrap()
                    .targets = view.candidates.clone();
                unsafe {
                    send(
                        control(hwnd, ID_LIST),
                        LB_RESETCONTENT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                    for target in &view.candidates {
                        let text = wide(&format!(
                            "{}  (window {})",
                            target.label().replace(['\r', '\n'], " "),
                            target.hwnd
                        ));
                        send(
                            control(hwnd, ID_LIST),
                            LB_ADDSTRING,
                            WPARAM(0),
                            LPARAM(text.as_ptr() as isize),
                        );
                    }
                    if view.candidates.len() == 1 {
                        send(control(hwnd, ID_LIST), LB_SETCURSEL, WPARAM(0), LPARAM(0));
                    }
                }
            }
            let text = if view.scanning {
                "Inspecting open chats; a cold accessibility tree may take 30 seconds.".into()
            } else if view.candidates.is_empty() {
                view.result.clone()
            } else {
                format!(
                    "{} chat window(s). Select one, then choose Arm selected chat.",
                    view.candidates.len()
                )
            };
            set_text(control(hwnd, ID_TEXT), &text);
            let selected =
                unsafe { send(control(hwnd, ID_LIST), LB_GETCURSEL, WPARAM(0), LPARAM(0)) }.0 >= 0;
            let _ = unsafe {
                EnableWindow(
                    control(hwnd, ID_ARM),
                    selected && !view.scanning && !view.armed(),
                )
            };
            let _ =
                unsafe { EnableWindow(control(hwnd, ID_REFRESH), !view.scanning && !view.armed()) };
        } else {
            let text = details_text(&view, self.development, &self.home);
            let changed = {
                let mut forms = self.forms.borrow_mut();
                let form = forms.get_mut(&(hwnd.0 as isize)).unwrap();
                if form.text == text {
                    false
                } else {
                    form.text = text.clone();
                    true
                }
            };
            if changed {
                set_text(control(hwnd, ID_TEXT), &text);
            }
            let _ =
                unsafe { EnableWindow(control(hwnd, ID_SELECT), !view.armed() && !view.scanning) };
            let _ = unsafe { EnableWindow(control(hwnd, ID_CANCEL), view.armed()) };
        }
        unsafe {
            send(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(self.icons[icon_index(&view)].0 as isize),
            );
            send(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(self.icons[icon_index(&view)].0 as isize),
            );
        }
    }
}

fn control(hwnd: HWND, id: usize) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), id as i32).unwrap_or_default() }
}
fn set_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(text.as_ptr())) };
}

fn details_text(view: &View, development: bool, home: &std::path::Path) -> String {
    let mut text = format!(
        "{}\r\n\r\nStatus: {}\r\nChat: {}\r\nLast check: {}\r\n",
        title(development),
        view.status,
        view.target
            .as_ref()
            .map(|t| t.label())
            .unwrap_or("None selected"),
        view.last_check
            .map(format_time)
            .unwrap_or_else(|| "Not checked".into())
    );
    if let Some(reset) = &view.reset {
        text.push_str(&format!(
            "Reset: {}\r\nMatched warning: {}\r\n",
            format_time(reset.at),
            reset.matched
        ));
    }
    if let Some(at) = view.resume_at {
        text.push_str(&format!("Planned resume: {}\r\n", format_time(at)));
    }
    text.push_str(&format!("\r\nLast result: {}\r\n\r\nGray <C>: unarmed. Green <C>: monitoring.\r\nYellow <C>: waiting for reset or submitting.\r\n\r\nMonitoring continues until cancelled or one resume is attempted.\r\nStart and exit manually. Every launch starts unarmed.\r\n\r\nApp data: {}", view.result, home.display()));
    if development {
        text.push_str("\r\n\r\nOFFLINE SIMULATOR: No real Codex chat is read or modified.\r\nChoose a Simulation scenario from the tray menu.");
    }
    text
}

unsafe extern "system" fn form_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = app() else {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    match msg {
        WM_COMMAND => {
            let id = wp.0 & 0xffff;
            if id == IDCANCEL.0 as usize {
                let _ = unsafe { DestroyWindow(hwnd) };
            } else if id == ID_LIST {
                app.refresh_form(hwnd);
            } else {
                app.command(id);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            app.layout(hwnd);
            LRESULT(0)
        }
        WM_TIMER => {
            app.refresh_form(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = (wp.0 & 0xffff) as u32;
            app.set_font(hwnd, app.preview_dpi.unwrap_or(dpi));
            let rect = unsafe { &*(lp.0 as *const RECT) };
            let _ = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            app.layout(hwnd);
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let dpi = app
                .forms
                .borrow()
                .get(&(hwnd.0 as isize))
                .map(|f| f.dpi)
                .unwrap_or(96);
            let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize = POINT {
                x: 600 * dpi as i32 / 96,
                y: 360 * dpi as i32 / 96,
            };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if app.chooser.get() == hwnd {
                app.chooser.set(HWND::default());
            }
            if app.details.get() == hwnd {
                app.details.set(HWND::default());
            }
            if let Some(form) = app.forms.borrow_mut().remove(&(hwnd.0 as isize))
                && !form.font.0.is_null()
            {
                let _ = unsafe { DeleteObject(form.font.into()) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

unsafe extern "system" fn root_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(app) = app() else {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    match msg {
        WM_TRAY if matches!(lp.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU) => {
            app.show_menu();
            LRESULT(0)
        }
        WM_OPEN_MENU => {
            app.show_menu();
            LRESULT(0)
        }
        WM_TIMER => {
            app.refresh_tray();
            LRESULT(0)
        }
        WM_CLOSE => {
            app.controller.cancel();
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            app.controller.cancel();
            let windows: Vec<_> = app.forms.borrow().keys().copied().collect();
            for window in windows {
                let _ = unsafe { DestroyWindow(HWND(window as *mut _)) };
            }
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &app.tray_data(&app.controller.snapshot()));
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ if msg == app.taskbar_created && msg != 0 => {
            app.tray_present.set(false);
            app.refresh_tray();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub fn run(
    controller: Controller,
    home: PathBuf,
    development: bool,
    details: bool,
    menu: bool,
    preview_dpi: Option<u32>,
) -> Result<(), String> {
    if development {
        crate::storage::Logger::new(&home).write(&format!(
            "Development launch: details={details}, menu={menu}"
        ));
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        });
        let icons = [1, 2, 3].map(|id| {
            LoadIconMetric(Some(instance()), PCWSTR(id as *const u16), LIM_SMALL)
                .unwrap_or_default()
        });
        if icons.iter().any(|icon| icon.0.is_null()) {
            return Err("Could not load application icons".into());
        }
        let class_name = wide(class(development));
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(root_proc),
            hInstance: instance(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIcon: icons[0],
            hIconSm: icons[0],
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(windows::core::Error::from_thread().to_string());
        }
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(form_proc),
            hInstance: instance(),
            lpszClassName: w!("CodexResumer.Form"),
            hCursor: LoadCursorW(None, IDC_ARROW).map_err(|e| e.to_string())?,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            hIcon: icons[0],
            hIconSm: icons[0],
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(windows::core::Error::from_thread().to_string());
        }
        let root = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(class_name.as_ptr()),
            w!("CodexResumer"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance()),
            None,
        )
        .map_err(|e| e.to_string())?;
        // Consume STARTUPINFO's show flag on the invisible owner. Otherwise a
        // launcher using SW_HIDE can hide the first user-requested dialog.
        let _ = ShowWindow(root, SW_HIDE);
        let _ = ShowWindow(root, SW_HIDE);
        let app = Rc::new(App {
            root,
            controller,
            home,
            development,
            preview_dpi,
            icons,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            forms: RefCell::new(HashMap::new()),
            chooser: Cell::new(HWND::default()),
            details: Cell::new(HWND::default()),
            tray_present: Cell::new(false),
            tray_signature: RefCell::new(String::new()),
        });
        APP.with(|a| *a.borrow_mut() = Some(app.clone()));
        app.refresh_tray();
        if !app.tray_present.get() {
            APP.with(|a| a.borrow_mut().take());
            let _ = DestroyWindow(root);
            return Err("Could not add the tray icon".into());
        }
        SetTimer(Some(root), 1, 500, None);
        if details {
            app.open_form(Kind::Details);
        }
        if menu {
            let _ = PostMessageW(Some(root), WM_OPEN_MENU, WPARAM(0), LPARAM(0));
        }
        let mut message = MSG::default();
        loop {
            let result = GetMessageW(&mut message, None, 0, 0).0;
            if result == 0 {
                break;
            }
            if result == -1 {
                return Err(windows::core::Error::from_thread().to_string());
            }
            let windows: Vec<_> = app.forms.borrow().keys().copied().collect();
            if !windows
                .into_iter()
                .any(|hwnd| IsDialogMessageW(HWND(hwnd as *mut _), &message).as_bool())
            {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        APP.with(|a| a.borrow_mut().take());
        drop(app);
        for icon in icons {
            let _ = DestroyIcon(icon);
        }
    }
    Ok(())
}

unsafe fn send(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { windows::Win32::UI::WindowsAndMessaging::SendMessageW(hwnd, msg, Some(wp), Some(lp)) }
}

#[cfg(test)]
#[path = "tests/ui.rs"]
mod tests;
