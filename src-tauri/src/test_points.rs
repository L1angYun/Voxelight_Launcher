//! Points where a test can step into a long file operation. Nothing outside tests.

use std::path::Path;

#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
pub(crate) type Hook = Box<dyn FnOnce() + Send>;
#[cfg(test)]
pub(crate) static HOOKS: std::sync::Mutex<Vec<(PathBuf, &'static str, Hook)>> = std::sync::Mutex::new(Vec::new());

/// A test's hook for this instance directory at a named point of an update:
/// `stage` before the copy, `backup` after the automatic backup, `commit`
/// before the swap, `entry` for each entry a folder listing names. Nothing
/// outside tests.
pub(crate) fn at(directory: &Path, point: &'static str) {
    #[cfg(test)]
    {
        let hook = {
            let mut hooks = HOOKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            hooks
                .iter()
                .position(|(path, name, _)| path == directory && *name == point)
                .map(|found| hooks.remove(found).2)
        };
        if let Some(hook) = hook {
            hook();
        }
    }
    #[cfg(not(test))]
    let _ = (directory, point);
}

/// Runs `hook` once when an update of `directory` reaches `point`.
#[cfg(test)]
pub(crate) fn hook(directory: &Path, point: &'static str, hook: impl FnOnce() + Send + 'static) {
    HOOKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push((directory.to_owned(), point, Box::new(hook)));
}
