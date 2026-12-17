// src/main.rs

// For release builds, hide the console window
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Context, Result}; 
use global_hotkey::{
    hotkey::{Code, HotKey, Modifiers},
    GlobalHotKeyManager, GlobalHotKeyEvent, HotKeyState,
};
use log::{debug, error, info, warn};
use std::{
    collections::HashMap, 
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, // Added Arc, Mutex, atomic for shared state
    thread, 
    ffi::OsString, 
    os::windows::ffi::OsStringExt
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoop}, 
};
// Corrected tray_icon imports: Using MenuItem from tray_icon::menu
use tray_icon::{
    menu::{accelerator::Accelerator, Menu, MenuEvent, MenuItem, PredefinedMenuItem}, 
    TrayIconBuilder, TrayIconEvent,
};
// Removed direct muda import

use winvd::{create_desktop, get_desktop_count, switch_desktop, move_window_to_desktop, get_desktop_by_window}; 

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM, LRESULT, BOOL, TRUE, FALSE, HINSTANCE},
    UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LEFT, VK_LWIN, VK_MENU, VK_RIGHT, VK_RWIN,
    },
    UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MESSAGEBOX_STYLE, GetForegroundWindow,
        IsWindow, IsWindowVisible, GetWindowLongW, GWL_STYLE, WS_CHILD,
        EnumWindows, GetWindowTextW, PeekMessageW, PM_REMOVE, TranslateMessage, DispatchMessageW, HHOOK, MSG,
        WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_QUIT,
        CallNextHookEx, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    },
};
use windows::core::PCWSTR; 

#[derive(Debug, Clone, Copy)]
enum CustomEvent {
    HotkeyTriggered(u32),
    PrevDesktop,
    NextDesktop,
    MoveWindowPrev,
    MoveWindowNext,
}

enum HotkeyAction {
    Switch(usize),      // Target desktop index for switching
    MoveWindow(usize),  // Target desktop index for moving window
    TogglePin,
}

// Type alias for our shared map of last active windows
type LastActiveWindowMap = Arc<Mutex<HashMap<u32, HWND>>>;

const TRAY_ICON_TOOLTIP: &str = "DeskHopper";
const MENU_ID_ABOUT_STR: &str = "about"; 
const MENU_ID_EXIT_STR: &str = "exit";   
const APP_NAME: &str = "DeskHopper";

const ICON_BYTES: &[u8] = include_bytes!("../icon.ico");

static EVENT_PROXY: Mutex<Option<EventLoopProxy<CustomEvent>>> = Mutex::new(None);
static HOOK_HANDLE: Mutex<Option<usize>> = Mutex::new(None);
static SWALLOW_ACTIVE: AtomicBool = AtomicBool::new(false);
static SWALLOW_MOVE_ACTIVE: AtomicBool = AtomicBool::new(false);

struct EnumCallbackData {
    target_desktop_id: u32,
    found_hwnd: Option<HWND>,
}

fn load_tray_icon() -> Result<tray_icon::Icon> { 
    let image = image::load_from_memory_with_format(ICON_BYTES, image::ImageFormat::Ico)
        .context("Failed to load icon from memory")?
        .to_rgba8();
    let (width, height) = image.dimensions();
    let icon_data = image.into_raw();
    tray_icon::Icon::from_rgba(icon_data, width, height)
        .context("Failed to create tray icon from RGBA data")
}

fn main() -> Result<()> {
    #[cfg(debug_assertions)]
    {
        env_logger::Builder::from_default_env()
            .filter_level(log::LevelFilter::Info)
            .init();
    }

    info!("{} starting...", APP_NAME);

    // Explicitly handle Result from EventLoopBuilder::build() then apply context
    let event_loop: EventLoop<CustomEvent> = EventLoopBuilder::<CustomEvent>::with_user_event()
        .build();
    let proxy: EventLoopProxy<CustomEvent> = event_loop.create_proxy();

    let mut hotkey_manager = GlobalHotKeyManager::new().context("Failed to initialize GlobalHotKeyManager")?;

    // Initialize the map for storing the last active window on each desktop
    let last_active_windows_map: LastActiveWindowMap = Arc::new(Mutex::new(HashMap::new()));
    
    let mut hotkey_actions: HashMap<u32, HotkeyAction> = HashMap::new();
    let mut registered_hotkey_structs: Vec<HotKey> = Vec::new();

    let _tray_icon = match setup_tray_icon() {
        Ok(icon) => icon,
        Err(e) => {
            let err_msg = format!("Failed to create system tray icon: {:?}\nApplication will exit.", e);
            error!("{}", err_msg);
            show_message_box("Error", &err_msg, MB_ICONERROR);
            return Err(e); 
        }
    };
    info!("System tray icon created.");

    if let Err(e) = register_hotkeys(&mut hotkey_manager, &mut hotkey_actions, &mut registered_hotkey_structs) {
        let err_msg = format!("Failed to register one or more hotkeys: {:?}\nSome hotkeys may not work.", e);
        error!("{}", err_msg);
        show_message_box("Hotkey Registration Error", &err_msg, MB_ICONERROR);
    }

    let hotkey_event_proxy = proxy.clone();
    thread::spawn(move || {
        let receiver = GlobalHotKeyEvent::receiver();
        info!("Hotkey listener thread started.");
        loop {
            match receiver.recv() {
                Ok(event) => {
                    debug!("GlobalHotKeyEvent received: {:?}", event);
                    if event.state == HotKeyState::Pressed {
                        if hotkey_event_proxy.send_event(CustomEvent::HotkeyTriggered(event.id)).is_err() {
                            error!("Failed to send hotkey event to main loop. Main loop likely exited.");
                            break; 
                        }
                    }
                }
                Err(e) => {
                    error!("Error receiving from global_hotkey channel: {:?}", e);
                    break; 
                }
            }
        }
        info!("Hotkey listener thread finished.");
    });

    // Spawn the low-level keyboard hook thread to override Ctrl+Win+Left/Right
    let ll_hook_proxy = proxy.clone();
    thread::spawn(move || {
        if let Err(e) = setup_low_level_keyboard_hook(ll_hook_proxy) {
            error!("Failed to set up low-level keyboard hook: {:?}", e);
        }
    });

    info!("Event loop starting. Application is running in the background.");

    // Clone Arc for the event loop closure
    let last_active_windows_map_for_loop = Arc::clone(&last_active_windows_map);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        // Poll for tray events
        match TrayIconEvent::receiver().try_recv() {
            Ok(tray_event) => {
                info!("Tray Event Received: id='{}', rect={:?}", tray_event.id.0, tray_event.icon_rect);
                match tray_event.id.0.as_str() { 
                    MENU_ID_ABOUT_STR => {
                        info!("'About DeskHopper' menu item clicked.");
                        show_about_dialog();
                    }
                    MENU_ID_EXIT_STR => {
                        info!("'Exit' menu item clicked. Shutting down.");
                        *control_flow = ControlFlow::Exit;
                    }
                    _ => {
                        debug!("Unhandled tray event ID: '{}'", tray_event.id.0);
                    }
                }
            }
            Err(_e) => {
                //error!("Error receiving tray event: {:?}", e);
            }
        }

        match MenuEvent::receiver().try_recv() {
            Ok(event) => {
                info!("menu event: {:?}", event);

                match event.id.0.as_str() {
                    MENU_ID_ABOUT_STR => {
                        info!("'About DeskHopper' menu item clicked.");
                        show_about_dialog();
                    }
                    MENU_ID_EXIT_STR => {
                        info!("'Exit' menu item clicked. Shutting down.");
                        *control_flow = ControlFlow::Exit;
                    }
                    _ => {
                        debug!("Unhandled tray event ID: '{}'", event.id.0);
                    }
                }
            }
            Err(_e) => {
                //error!("Error receiving menu event: {:?}", e);
            }
        }

        match event {
            Event::NewEvents(_) => (),
            Event::WindowEvent { event, .. } => {
                if event == WindowEvent::CloseRequested {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::MainEventsCleared => (),
            Event::RedrawRequested(_) => (),
            Event::LoopDestroyed => {
                info!("Event loop destroyed.");
                if let Some(handle) = HOOK_HANDLE.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    unsafe { let _ = UnhookWindowsHookEx(HHOOK(handle as *mut std::ffi::c_void)); }
                    info!("Low-level keyboard hook removed.");
                }
            }
            Event::UserEvent(custom_event) => {
                match custom_event {
                    // Match on the single HotkeyTriggered variant
                    CustomEvent::HotkeyTriggered(id) => {
                        if let Some(action) = hotkey_actions.get(&id) {
                            match action {
                                HotkeyAction::Switch(desktop_idx) => {
                                    info!("Switch Hotkey ID {} pressed, switching to desktop index {}", id, desktop_idx);
                                    handle_switch_to_desktop(*desktop_idx, &last_active_windows_map_for_loop);
                                }
                                HotkeyAction::MoveWindow(desktop_idx) => {
                                    info!("Move Window Hotkey ID {} pressed, moving window to desktop index {}", id, desktop_idx);
                                    handle_move_window_to_desktop(*desktop_idx);
                                }
                                HotkeyAction::TogglePin => {
                                    info!("Toggle pin hotkey ID {} pressed.", id);
                                    toggle_foreground_window_pin();
                                }
                            }
                        } else {
                            warn!("Received unknown hotkey ID via UserEvent: {}", id);
                        }
                    }
                    CustomEvent::PrevDesktop => {
                        info!("Ctrl+Win+Left pressed -> switching to previous desktop (wrapping).");
                        handle_switch_wrapping(-1, &last_active_windows_map_for_loop);
                    }
                    CustomEvent::NextDesktop => {
                        info!("Ctrl+Win+Right pressed -> switching to next desktop (wrapping).");
                        handle_switch_wrapping(1, &last_active_windows_map_for_loop);
                    }
                    CustomEvent::MoveWindowPrev => {
                        info!("Ctrl+Alt+Left pressed -> moving window to previous desktop (wrapping).");
                        handle_move_window_wrapping(-1);
                    }
                    CustomEvent::MoveWindowNext => {
                        info!("Ctrl+Alt+Right pressed -> moving window to next desktop (wrapping).");
                        handle_move_window_wrapping(1);
                    }
                }
            }
            _ => (),
        }
    }); 
    
    #[allow(unreachable_code)]
    Ok(())
} 

fn setup_tray_icon() -> Result<tray_icon::TrayIcon> {
    let icon_data = load_tray_icon().context("Failed to load icon for tray")?;
    // `menu` does not need to be mutable as `append` takes `&self` and returns `Result<&Self>`.
    let menu = Menu::new(); 

    // MenuItem::new from tray_icon::menu (which is muda::MenuItem)
    // takes (text: S, enabled: bool, accelerator: Option<Accelerator>)
    // The string used for `text` is what MenuId will wrap if not specified otherwise.
    // The TrayIconEvent.id.0 will be this string.
    
    let about_item = MenuItem::with_id(MENU_ID_ABOUT_STR, MENU_ID_ABOUT_STR, true, None::<Accelerator>); 
    menu.append(&about_item).context("Failed to append About item")?;

    menu.append(&PredefinedMenuItem::separator()).context("Failed to append separator")?;

    let exit_item = MenuItem::with_id(MENU_ID_EXIT_STR, MENU_ID_EXIT_STR, true, None::<Accelerator>);
    menu.append(&exit_item).context("Failed to append Exit item")?;

    let tray_instance = TrayIconBuilder::new()
        .with_menu(Box::new(menu)) 
        .with_tooltip(TRAY_ICON_TOOLTIP)
        .with_icon(icon_data) 
        .build()
        .context("Failed to build system tray icon")?;
    Ok(tray_instance)
}

fn register_hotkeys(
    manager: &mut GlobalHotKeyManager,
    actions: &mut HashMap<u32, HotkeyAction>, 
    registered_vec: &mut Vec<HotKey>, 
) -> Result<()> {
    info!("Registering hotkeys...");

    for i in 1..=9 {
        let code = number_to_code(i).context(format!("Invalid number for code: {}", i))?;
        let hotkey = HotKey::new(Some(Modifiers::CONTROL), code);
        manager.register(hotkey).context(format!("Failed to register RCtrl+{}", i))?;
        actions.insert(hotkey.id(), HotkeyAction::Switch((i - 1) as usize)); 
        registered_vec.push(hotkey); 
        info!("Registered SWITCH RCtrl+{} -> Desktop Index {}", i, i - 1);
    }
    let hotkey_0_switch = HotKey::new(Some(Modifiers::CONTROL), Code::Digit0);
    manager.register(hotkey_0_switch).context("Failed to register RCtrl+0 for SWITCH")?;
    actions.insert(hotkey_0_switch.id(), HotkeyAction::Switch(9)); 
    registered_vec.push(hotkey_0_switch); 
    info!("Registered SWITCH RCtrl+0 -> Desktop Index 9");

    for i in 1..=9 {
        let code = number_to_code(i).context(format!("Invalid number for code: {}", i))?;
        let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), code);
        manager.register(hotkey).context(format!("Failed to register RCtrl+Shift+{}", i))?;
        actions.insert(hotkey.id(), HotkeyAction::MoveWindow((i - 1) as usize));
        registered_vec.push(hotkey);
        info!("Registered MOVE RCtrl+Shift+{} -> Desktop Index {}", i, i - 1);
    }
    let hotkey_0_move = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Digit0);
    manager.register(hotkey_0_move).context("Failed to register RCtrl+Shift+0 for MOVE")?;
    actions.insert(hotkey_0_move.id(), HotkeyAction::MoveWindow(9));
    registered_vec.push(hotkey_0_move);
    info!("Registered MOVE RCtrl+Shift+0 -> Desktop Index 9");

    for (code, key_name) in [(Code::ArrowUp, "Up"), (Code::KeyW, "W")] {
        let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), code);
        manager
            .register(hotkey)
            .context(format!("Failed to register Ctrl+Alt+{}", key_name))?;
        actions.insert(hotkey.id(), HotkeyAction::TogglePin);
        registered_vec.push(hotkey);
        info!("Registered Ctrl+Alt+{} to toggle window pinning.", key_name);
    }

    info!("All hotkeys registration attempted.");
    Ok(())
}

fn number_to_code(num: u32) -> Result<Code> {
    match num {
        1 => Ok(Code::Digit1), 2 => Ok(Code::Digit2), 3 => Ok(Code::Digit3),
        4 => Ok(Code::Digit4), 5 => Ok(Code::Digit5), 6 => Ok(Code::Digit6),
        7 => Ok(Code::Digit7), 8 => Ok(Code::Digit8), 9 => Ok(Code::Digit9),
        0 => Ok(Code::Digit0),
        _ => Err(anyhow::anyhow!("Number out of range for hotkey code")),
    }
}

fn handle_switch_wrapping(direction: i64, last_active_map: &LastActiveWindowMap) {
    match winvd::get_current_desktop() {
        Ok(d) => {
            if let Ok(idx) = d.get_index() {
                let current = idx as i64;
                let count = get_desktop_count().unwrap_or(1) as i64;
                if count <= 1 {
                    return;
                }
                let mut target = current + direction;
                if target < 0 {
                    target = count - 1;
                }
                if target >= count {
                    target = 0;
                }
                handle_switch_to_desktop(target as usize, last_active_map);
            }
        }
        Err(e) => error!("Could not get current desktop for wrapped switch: {:?}", e),
    }
}

fn handle_move_window_wrapping(direction: i64) {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0 == std::ptr::null_mut() {
        error!("Failed to get foreground window handle for wrapped move.");
        return;
    }

    match winvd::get_current_desktop() {
        Ok(d) => {
            if let Ok(idx) = d.get_index() {
                let current = idx as i64;
                let count = get_desktop_count().unwrap_or(1) as i64;
                if count <= 1 {
                    return;
                }
                let mut target = current + direction;
                if target < 0 {
                    target = count - 1;
                }
                if target >= count {
                    target = 0;
                }
                match move_window_to_desktop(target as u32, &hwnd) {
                    Ok(_) => info!("Moved window {:?} to desktop index {} (wrapped).", hwnd, target),
                    Err(e) => error!("Failed to move window {:?} to desktop index {}: {:?}", hwnd, target, e),
                }
            }
        }
        Err(e) => error!("Could not get current desktop for wrapped move: {:?}", e),
    }
}

fn handle_switch_to_desktop(target_desktop_idx_0_based: usize, _last_active_map: &LastActiveWindowMap) {
    info!("Attempting to SWITCH to desktop index: {}", target_desktop_idx_0_based);

    // No focus manipulation whatsoever: only switch desktops and leave
    // focus and Z-order entirely to Windows.

    let mut switched_successfully = false;

    match get_desktop_count() {
        Ok(current_count_u32) => {
            let current_count = current_count_u32 as usize; 
            info!("Current virtual desktop count: {}", current_count);
            if target_desktop_idx_0_based < current_count {
                match switch_desktop(target_desktop_idx_0_based as u32) { 
                    Ok(_) => {
                        info!("Switched to desktop index {} successfully.", target_desktop_idx_0_based);
                        switched_successfully = true;
                    },
                    Err(e) => error!("Failed to switch to desktop index {}: {:?}", target_desktop_idx_0_based, e),
                }
            } else {
                info!(
                    "Target desktop index {} is out of range (current count {}). Creating new desktops.",
                    target_desktop_idx_0_based, current_count
                );
                let desktops_to_create = target_desktop_idx_0_based - current_count + 1;
                for i in 0..desktops_to_create {
                    match create_desktop() {
                        Ok(new_desktop_id) => info!(
                            "Created new desktop (iteration {}/{}), ID: {:?}",
                            i + 1, desktops_to_create, new_desktop_id
                        ),
                        Err(e) => {
                            error!("Failed to create new desktop (iteration {}): {:?}", i + 1, e);
                            show_message_box(
                                "Desktop Creation Error",
                                &format!("Failed to create a new virtual desktop: {:?}.\nPlease ensure resources and permissions.", e),
                                MB_ICONERROR);
                            return;
                        }
                    }
                }
                match switch_desktop(target_desktop_idx_0_based as u32) {
                    Ok(_) => {
                        info!("Switched to newly created desktop index {} successfully.", target_desktop_idx_0_based);
                        switched_successfully = true;
                    }
                    Err(e) => error!("Failed to switch to newly created desktop index {}: {:?}", target_desktop_idx_0_based, e),
                }
            }
        }
        Err(e) => {
            error!("Failed to get virtual desktop count: {:?}", e);
            show_message_box(
                "Virtual Desktop Error",
                &format!("Failed to get virtual desktop count: {:?}.\nSwitching aborted.", e),
                MB_ICONERROR);
        }
    }

    if switched_successfully {
        info!("Switched successfully; leaving focus and Z-order untouched.");
    }
}

// Focus handling fully removed: switching desktops never touches focus,
// foreground windows, or Z-order. These stubs remain only so existing call
// sites compile; they intentionally do nothing.
extern "system" fn enum_windows_proc_focus(_hwnd: HWND, _lparam: LPARAM) -> BOOL {
    TRUE
}

// Updated to accept and use the last_active_map
fn focus_a_window_on_current_desktop(_current_desktop_id: u32, _last_active_map: &LastActiveWindowMap) -> Result<()> {
    Ok(())
}

fn handle_move_window_to_desktop(target_desktop_idx_0_based: usize) {
    info!("Attempting to MOVE foreground window to desktop index: {}", target_desktop_idx_0_based);
    
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0 == std::ptr::null_mut() {
        error!("Failed to get foreground window handle.");
        return;
    }
    info!("Foreground window HWND: {:?}", hwnd);

    match get_desktop_count() {
        Ok(current_count_u32) => {
            let current_count = current_count_u32 as usize;
            if target_desktop_idx_0_based >= current_count {
                info!(
                    "Target desktop index {} for MOVE is out of range (current count {}). Creating new desktops.",
                    target_desktop_idx_0_based, current_count
                );
                let desktops_to_create = target_desktop_idx_0_based - current_count + 1;
                for i in 0..desktops_to_create {
                    match create_desktop() {
                        Ok(_new_desktop_id) => info!(
                            "Created new desktop for MOVE (iteration {}/{})",
                             i + 1, desktops_to_create
                        ),
                        Err(e) => {
                            error!("Failed to create new desktop for MOVE (iteration {}): {:?}", i + 1, e);
                            show_message_box(
                                "Desktop Creation Error",
                                &format!("Failed to create a new virtual desktop for move: {:?}.", e),
                                MB_ICONERROR);
                            return;
                        }
                    }
                }
            }
            match move_window_to_desktop(target_desktop_idx_0_based as u32, &hwnd) {
                Ok(_) => info!("Successfully moved window {:?} to desktop index {}.", hwnd, target_desktop_idx_0_based),
                Err(e) => {
                    error!("Failed to move window {:?} to desktop index {}: {:?}", hwnd, target_desktop_idx_0_based, e);
                    show_message_box(
                        "Move Window Error",
                        &format!("Failed to move window: {:?}.\nEnsure the window is valid and not minimized/special.", e),
                        MB_ICONERROR);
                }
            }
        }
        Err(e) => {
            error!("Failed to get virtual desktop count for MOVE operation: {:?}", e);
             show_message_box(
                "Virtual Desktop Error",
                &format!("Failed to get virtual desktop count for move: {:?}.\nMove aborted.", e),
                MB_ICONERROR);
        }
    }
}

fn toggle_foreground_window_pin() {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        error!("Failed to get foreground window handle for pin toggle.");
        return;
    }

    match winvd::is_pinned_window(hwnd) {
        Ok(true) => match winvd::unpin_window(hwnd) {
            Ok(()) => info!("Unpinned foreground window {:?}.", hwnd),
            Err(e) => error!("Failed to unpin foreground window {:?}: {:?}", hwnd, e),
        },
        Ok(false) => match winvd::pin_window(hwnd) {
            Ok(()) => info!("Pinned foreground window {:?} on all desktops.", hwnd),
            Err(e) => error!("Failed to pin foreground window {:?}: {:?}", hwnd, e),
        },
        Err(e) => error!(
            "Failed to check pin state for foreground window {:?}: {:?}",
            hwnd, e
        ),
    }
}

fn setup_low_level_keyboard_hook(proxy: EventLoopProxy<CustomEvent>) -> Result<()> {
    {
        let mut guard = EVENT_PROXY.lock().unwrap_or_else(|p| p.into_inner());
        *guard = Some(proxy);
    }

    unsafe {
        // LL hooks are invoked newest-first. Explorer re-registers its own hook
        // (e.g. on shell restart), which would beat ours. Re-register periodically
        // so our hook always stays ahead of Explorer's.
        loop {
            let hook = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                HINSTANCE(std::ptr::null_mut()),
                0,
            )
            .context("Failed to install low-level keyboard hook (WH_KEYBOARD_LL)")?;

            {
                let mut guard = HOOK_HANDLE.lock().unwrap_or_else(|p| p.into_inner());
                *guard = Some(hook.0 as usize);
            }

            info!("Low-level keyboard hook (re)installed. Ctrl+Win+Left/Right overridden.");

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return Ok(());
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            {
                let mut guard = HOOK_HANDLE.lock().unwrap_or_else(|p| p.into_inner());
                *guard = None;
            }
            let _ = UnhookWindowsHookEx(HHOOK(hook.0));
        }
    }
}

unsafe extern "system" fn low_level_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = kb.vkCode;

        let ctrl_down = (unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
        let win_down = (unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) } as u16 & 0x8000) != 0
            || (unsafe { GetAsyncKeyState(VK_RWIN.0 as i32) } as u16 & 0x8000) != 0;
        let alt_down = (unsafe { GetAsyncKeyState(VK_MENU.0 as i32) } as u16 & 0x8000) != 0;

        let is_arrow = vk == VK_LEFT.0 as u32 || vk == VK_RIGHT.0 as u32;
        let msg = wparam.0 as u32;
        let is_key_msg = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN || msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_arrow && ctrl_down && win_down && is_key_msg {
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let was_active = SWALLOW_ACTIVE.swap(true, Ordering::SeqCst);
                if !was_active {
                    let event = if vk == VK_LEFT.0 as u32 { CustomEvent::PrevDesktop } else { CustomEvent::NextDesktop };
                    if let Some(proxy) = EVENT_PROXY.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                        info!("Sending {:?} to event loop.", event);
                        let _ = proxy.send_event(event);
                    }
                }
            } else {
                SWALLOW_ACTIVE.store(false, Ordering::SeqCst);
            }
            return LRESULT(1);
        }

        if is_arrow && ctrl_down && alt_down && !win_down && is_key_msg {
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let was_active = SWALLOW_MOVE_ACTIVE.swap(true, Ordering::SeqCst);
                if !was_active {
                    let event = if vk == VK_LEFT.0 as u32 { CustomEvent::MoveWindowPrev } else { CustomEvent::MoveWindowNext };
                    if let Some(proxy) = EVENT_PROXY.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                        info!("Sending {:?} to event loop.", event);
                        let _ = proxy.send_event(event);
                    }
                }
            } else {
                SWALLOW_MOVE_ACTIVE.store(false, Ordering::SeqCst);
            }
            return LRESULT(1);
        }
    }

    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn show_about_dialog() {
    let message = format!(
        "{}\nVersion: {}\n\n\
        Allows switching virtual desktops 1-10 using RCtrl + <Number> (RCtrl+0 for Desktop 10).\n\
        As well as switching to the next and previous desktop via Ctrl + Win + Left/Right Arrow, overriding Windows' default behavior (sluggish animation when animations are on).\n\
        Move the focused window to the next/previous desktop via Ctrl + Alt + Left/Right Arrow.\n\
        Toggle the focused window on all desktops via Ctrl + Alt + Up (or Ctrl + Alt + W).\n\n\
        Author: Joona Kulmala <jmkulmala@gmail.com>.\n\n\
        Contributor(s): Ege Karadeniz <ege.karadeniz@yahoo.com>.",
        APP_NAME,
        env!("CARGO_PKG_VERSION")
    );
    show_message_box("About", &message, MB_ICONINFORMATION);
}

fn show_message_box(title: &str, text: &str, flags: MESSAGEBOX_STYLE) {
    let lpcwstr_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let lpcwstr_text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        MessageBoxW(
            HWND(std::ptr::null_mut()),
            PCWSTR(lpcwstr_text.as_ptr()),
            PCWSTR(lpcwstr_title.as_ptr()),
            flags,
        );
    }
}

