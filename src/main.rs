#![cfg_attr(not(test), windows_subsystem = "windows")]
#![cfg_attr(test, windows_subsystem = "console")]

mod config;
mod layout;
mod resources;
mod virtual_keyboard;
mod winapi;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;
use std::{env, fs};

use anyhow::{Context, Result};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_CAPITAL;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use winmsg_executor::{FilterResult, MessageLoop};

use crate::layout::{KeyAction, Layout};
use crate::virtual_keyboard::VirtualKeyboard;
use crate::winapi::keyboard::{self, KeyEvent, KeyType};
use crate::winapi::{AutoStartEntry, StaticIcon, TrayIcon, TrayIconEvent};

fn load_config() -> Result<Layout> {
    let config_file = env::args_os()
        .nth(1)
        .unwrap_or_else(|| "config.toml".into());

    let mut config_file = Path::new(&config_file);

    // Could not find the configuration file in current working directory.
    // Check if a config file with same name exists next to our executable.
    let mut path_buf;
    if !config_file.exists() && config_file.is_relative() {
        path_buf = env::current_exe()?;
        path_buf.pop();
        path_buf.push(config_file);
        config_file = path_buf.as_path();
    }

    let config_file = config_file.canonicalize().context(format!(
        "cannot load configuration file {}",
        config_file.display()
    ))?;

    Layout::parse_toml(&fs::read_to_string(config_file)?)
}

#[derive(Debug, Clone, Copy)]
enum EnableState {
    Enabled,
    Disabled,
    ReEnabled,
}

struct App {
    running_in_terminal: bool,
    autostart: AutoStartEntry<'static>,
    tray_icon: TrayIcon,
    enable_state: Cell<EnableState>,
}

impl App {
    fn new() -> Self {
        keyboard::hook_enable();
        Self {
            // Display debug and panic output when launched from a terminal.
            // Not only checks if we are running from a terminal but also attaches to it.
            running_in_terminal: winapi::console_check(),
            autostart: AutoStartEntry::new("kbremap"),
            tray_icon: TrayIcon::new(StaticIcon::from_rc_numeric(resources::ICON_KEYBOARD)),
            enable_state: Cell::new(EnableState::Enabled),
        }
    }

    fn toggle_autostart(&self) {
        if let Err(err) = self.autostart.toggle() {
            eprintln!("Failed to update autostart: {err:#}");
        }
    }

    fn toggle_debug_console(&self) {
        if winapi::console_check() {
            winapi::console_close();
        } else {
            winapi::console_open();
        }
    }

    fn toggle_enabled(&self) {
        match self.enable_state.get() {
            EnableState::Enabled | EnableState::ReEnabled => {
                self.tray_icon
                    .set_icon(StaticIcon::from_rc_numeric(resources::ICON_KEYBOARD_DELETE));
                self.enable_state.set(EnableState::Disabled);
                keyboard::hook_disable();
            }
            EnableState::Disabled => {
                self.tray_icon
                    .set_icon(StaticIcon::from_rc_numeric(resources::ICON_KEYBOARD));
                self.enable_state.set(EnableState::ReEnabled);
                keyboard::hook_enable();
            }
        }
    }

    fn exit(&self) {
        keyboard::hook_disable();
        unsafe { PostQuitMessage(0) };
    }
}

fn remap_keys(mut key_event: KeyEvent, kb: &mut VirtualKeyboard, enable_state: &Cell<EnableState>) {
    if matches!(enable_state.get(), EnableState::ReEnabled) {
        kb.reset();
        enable_state.set(EnableState::Enabled);
    }

    let remap = if key_event.up {
        kb.release_key(key_event.scan_code)
    } else {
        kb.press_key(key_event.scan_code)
    };

    // Make sure the caps lock state stays in sync with our layout.
    // We can get out of sync when caps lock is pressed in elevated context
    // but our program is not elevated. In which we turn want to toggle the
    // caps lock state back to what we expect it to be.
    if kb.caps_lock_enabled() != keyboard::caps_lock_enabled() {
        keyboard::send_key(KeyEvent {
            up: false,
            key: KeyType::VirtualKey(VK_CAPITAL as _),
            ..key_event
        });
        keyboard::send_key(KeyEvent {
            up: true,
            key: KeyType::VirtualKey(VK_CAPITAL as _),
            ..key_event
        });
        println!("caps lock toggled");
    }

    match remap {
        None => println!("{key_event} forwarded"),
        Some(KeyAction::Ignore) => {
            println!("{key_event} ignored");
            return;
        }
        Some(KeyAction::Character(c)) => {
            if let Some(virtual_key) = keyboard::get_virtual_key(c) {
                println!("{key_event} remapped to `{c}` as virtual key");
                key_event.key = KeyType::VirtualKey(virtual_key);
            } else {
                println!("{key_event} remapped to `{c}` as unicode input");
                key_event.key = KeyType::Unicode(c);
            }
        }
        Some(KeyAction::VirtualKey(virtual_key)) => {
            println!("{key_event} remapped to virtual key {virtual_key:#04X}");
            key_event.key = KeyType::VirtualKey(virtual_key);
        }
    }

    keyboard::send_key(key_event);
}

fn run() -> Result<()> {
    let layout = load_config()?;
    let app = Rc::new(App::new());

    const MENU_RUN_ADMIN: u32 = 1;
    const MENU_STARTUP: u32 = 2;
    const MENU_DEBUG: u32 = 3;
    const MENU_DISABLE: u32 = 4;
    const MENU_EXIT: u32 = 5;

    app.tray_icon.on_menu({
        let app = Rc::downgrade(&app);
        move |menu| {
            let Some(app) = app.upgrade() else {
                return false;
            };

            let flag_checked = |condition| if condition { MF_CHECKED } else { 0 };
            let flag_disabled = |condition| if condition { MF_DISABLED } else { 0 };

            let is_elevated = winapi::is_elevated();

            menu.add_entry(
                MENU_RUN_ADMIN,
                flag_checked(is_elevated) | flag_disabled(is_elevated),
                c"Run as &Administrator",
            );
            menu.add_entry(
                MENU_STARTUP,
                flag_checked(app.autostart.is_registered()),
                c"Run at system &startup",
            );
            menu.add_entry(
                MENU_DEBUG,
                flag_checked(winapi::console_check()) | flag_disabled(app.running_in_terminal),
                c"Show debug &output",
            );
            menu.add_entry(
                MENU_DISABLE,
                flag_checked(matches!(app.enable_state.get(), EnableState::Disabled)),
                c"&Disable",
            );
            menu.add_entry(MENU_EXIT, 0, c"E&xit");

            true
        }
    });

    app.tray_icon.on_event({
        let app = Rc::downgrade(&app);
        move |event| {
            let Some(app) = app.upgrade() else {
                return;
            };

            match event {
                TrayIconEvent::Click => {} // ignore
                TrayIconEvent::DoubleClick => app.toggle_enabled(),
                TrayIconEvent::MenuItem(MENU_STARTUP) => app.toggle_autostart(),
                TrayIconEvent::MenuItem(MENU_DEBUG) => app.toggle_debug_console(),
                TrayIconEvent::MenuItem(MENU_RUN_ADMIN) => {
                    if winapi::elevate() {
                        app.exit();
                    }
                }
                TrayIconEvent::MenuItem(MENU_DISABLE) => app.toggle_enabled(),
                TrayIconEvent::MenuItem(MENU_EXIT) => app.exit(),
                TrayIconEvent::MenuItem(_) => unreachable!(),
            }
        }
    });

    let kb = RefCell::new(VirtualKeyboard::new(layout));
    MessageLoop::run(|_msg_loop, msg| {
        if !msg.hwnd.is_null() || msg.message != keyboard::MSG_ID_KEY_EVENTS_AVAILABLE {
            return FilterResult::Forward;
        }

        // This closure cannot be re-entered while the keyboard is borrowed
        // as long as the following lines do not create a nested message loop.
        let mut kb = kb.borrow_mut();
        while let Some(key) = keyboard::next_key_event() {
            remap_keys(key, &mut kb, &app.enable_state);
        }
        FilterResult::Drop
    });

    Ok(())
}

fn report_error(message: &str) {
    if winapi::console_check() {
        eprintln!("Error: {message}");
    } else {
        winapi::show_error_dialog(message);
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            report_error(&format!("{err:#}"));
            ExitCode::FAILURE
        }
    }
}
