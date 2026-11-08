use std::env;
use std::mem;
use std::ptr;

use windows_strings::{HSTRING, PCWSTR};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }

        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len: u32 = 0;
        let res = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            mem::size_of_val(&elevation) as u32,
            &mut ret_len,
        );
        CloseHandle(token);

        if res == 0 {
            return false;
        }

        elevation.TokenIsElevated != 0
    }
}

pub fn elevate() -> bool {
    let (Ok(exe), Ok(dir)) = (env::current_exe(), env::current_dir()) else {
        return false;
    };
    let exe = HSTRING::from(exe.as_os_str());
    let dir = HSTRING::from(dir.as_os_str());

    // GetCommandLineW returns a process-owned, NUL-terminated string. The
    // argument slice still ends at that same terminator.
    let command = PCWSTR::from_raw(unsafe { GetCommandLineW() });
    let args = arguments(unsafe { command.as_wide() });
    let ret = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            windows_sys::w!("runas"),
            exe.as_ptr(),
            if args.is_empty() {
                ptr::null()
            } else {
                args.as_ptr()
            },
            dir.as_ptr(),
            SW_NORMAL,
        )
    };

    // Per ShellExecute docs, values > 32 indicate success.
    ret as isize > 32
}

// Only argv[0] has simple quote rules. Preserve the rest verbatim so the
// elevated process parses empty arguments, quotes and backslashes itself.
fn arguments(command: &[u16]) -> &[u16] {
    let mut quoted = false;
    for (i, &unit) in command.iter().enumerate() {
        if unit == b'"' as u16 {
            quoted = !quoted;
        } else if !quoted && (unit == b' ' as u16 || unit == b'\t' as u16) {
            return &command[i + 1..];
        }
    }
    &[]
}

pub fn show_error_dialog(message: &str) {
    let message = HSTRING::from(message);
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            message.as_ptr(),
            windows_sys::w!("kbremap Error"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwards_original_arguments() {
        for (command, expected) in [
            ("kbremap.exe", ""),
            (r#"kbremap.exe """#, r#""""#),
            (r#""C:\Program Files\kbremap.exe""#, ""),
            (
                r#"kbremap.exe "C:\Tést Folder\config.toml""#,
                r#""C:\Tést Folder\config.toml""#,
            ),
            (r#""C:\My App\kbremap.exe" "" "a\\""#, r#""" "a\\""#),
            ("kbremap.exe\tconfig.toml", "config.toml"),
        ] {
            let command = HSTRING::from(command);
            assert_eq!(arguments(&command), &*HSTRING::from(expected));
        }
    }
}
