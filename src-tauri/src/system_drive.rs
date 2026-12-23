//! `SystemDrive` for a process that was started without it.
//!
//! Versions up to 0.8.0-beta.3 ran an update without this variable. Windows then
//! leaves `%SystemDrive%` unexpanded in the variables built from it, such as
//! `ProgramData`, and programs create a folder of that name wherever they run.
//! Those versions still start the setup and the launcher of the next one.

use std::ffi::OsString;

const NAME: &str = "SystemDrive";

/// What to set so that the environment is whole again; nothing if it already is.
fn missing(vars: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    let value = |wanted: &str| {
        vars.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted)).and_then(|(_, value)| value.to_str())
    };
    if value(NAME).is_some_and(|drive| !drive.is_empty()) {
        return Vec::new();
    }
    let Some(drive) = value("SystemRoot").and_then(|root| root.get(..2)).filter(|drive| drive.ends_with(':')) else {
        return Vec::new();
    };
    let mark = format!("%{NAME}%").to_ascii_lowercase();
    vars.iter()
        .filter(|(name, _)| !name.to_string_lossy().starts_with('='))
        .filter_map(|(name, value)| {
            let rest = value.to_str().filter(|value| value.to_ascii_lowercase().starts_with(&mark))?;
            Some((name.clone(), format!("{drive}{}", &rest[mark.len()..]).into()))
        })
        .chain(std::iter::once((NAME.into(), drive.into())))
        .collect()
}

/// Call this before the process has a second thread.
pub fn restore() {
    for (name, value) in missing(&std::env::vars_os().collect::<Vec<_>>()) {
        std::env::set_var(name, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|(name, value)| (name.into(), value.into())).collect()
    }

    #[test]
    fn the_drive_comes_from_the_windows_folder() {
        let broken = vars(&[
            ("=C:", r"C:\%SystemDrive%"),
            ("ProgramData", r"%SystemDrive%\ProgramData"),
            ("PUBLIC", r"%systemdrive%\Users\Public"),
            ("SystemRoot", r"D:\Windows"),
            ("TEMP", r"D:\Temp"),
        ]);
        assert_eq!(
            missing(&broken),
            vars(&[("ProgramData", r"D:\ProgramData"), ("PUBLIC", r"D:\Users\Public"), ("SystemDrive", "D:")])
        );
    }

    #[test]
    fn a_whole_environment_stays_as_it_is() {
        assert!(missing(&vars(&[("SYSTEMDRIVE", "C:"), ("SystemRoot", r"C:\Windows"), ("NOTE", "%SystemDrive%")])).is_empty());
        assert!(missing(&vars(&[("ProgramData", r"%SystemDrive%\ProgramData")])).is_empty(), "no Windows folder to go by");
        assert!(missing(&vars(&[("SystemRoot", r"\\server\Windows")])).is_empty());
    }
}
