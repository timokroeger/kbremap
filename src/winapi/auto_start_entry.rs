use std::ffi::OsString;
use std::path::Path;
use std::{env, io};

use anyhow::Result;
use windows_registry::{CURRENT_USER, Key};
use windows_strings::HSTRING;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub struct AutoStartEntry<'a> {
    name: &'a str,
}

impl<'a> AutoStartEntry<'a> {
    pub fn new(name: &'a str) -> Self {
        Self { name }
    }

    pub fn is_registered(&self) -> bool {
        let Ok(exe) = env::current_exe() else {
            return false;
        };
        CURRENT_USER
            .open(RUN_KEY)
            .is_ok_and(|key| self.matches(&key, &exe).unwrap_or(false))
    }

    fn matches(&self, key: &Key, exe: &Path) -> io::Result<bool> {
        match key.get_hstring(self.name).map_err(io::Error::from) {
            Ok(value) => Ok(matches_exe(&value, exe)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }

    pub fn toggle(&self) -> Result<()> {
        let exe = env::current_exe()?;
        let key = CURRENT_USER.create(RUN_KEY)?;
        if self.matches(&key, &exe)? {
            key.remove_value(self.name)?;
        } else {
            key.set_hstring(self.name, &command(&exe))?;
        }
        Ok(())
    }
}

fn command(exe: &Path) -> HSTRING {
    let mut quoted = OsString::from("\"");
    quoted.push(exe);
    quoted.push("\"");
    quoted.into()
}

fn matches_exe(value: &HSTRING, exe: &Path) -> bool {
    *value == command(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_the_quoted_command() {
        let exe = Path::new(r"C:\Tést Folder\kbremap.exe");
        let quoted = HSTRING::from(r#""C:\Tést Folder\kbremap.exe""#);
        assert_eq!(command(exe), quoted);
        assert!(matches_exe(&quoted, exe));
        assert!(!matches_exe(&HSTRING::from(exe.as_os_str()), exe));
        assert!(!matches_exe(&quoted, Path::new(r"C:\other\kbremap.exe")));
    }
}
