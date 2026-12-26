//! Names what a failed start or a crash was about, from text the game, its
//! loader or Java wrote. Only the part of a log that ended the game counts:
//! most warnings and many exceptions in a modded log are harmless.
//! A rule that is not sure returns nothing, and the page shows the log.

use crate::mod_metadata::{cached_metadata_from, open_jar};
use crate::storage::{linked, safe_join};
use serde::Serialize;
use std::{cell::OnceCell, collections::HashSet, hash::{DefaultHasher, Hash, Hasher}, io::Read, path::{Path, PathBuf}, sync::atomic::{AtomicUsize, Ordering}};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Cause {
    /// The loader printed its own way out. `items` holds those lines.
    LoaderAdvice,
    FabricApi,
    /// A mod wants a newer loader. `subject` is the loader, `detail` the version.
    LoaderVersion,
    Dependencies,
    WrongGameVersion,
    DuplicateMods,
    ModFailed,
    /// A mod is close to the failure, but Minecraft code is in between.
    ModSuspected,
    /// `subject` calls what the installed version of `detail` does not have.
    VersionMismatch,
    MixinFailed,
    BrokenJar,
    BrokenConfig,
    JavaTooOld,
    JavaTooNew,
    JavaOption,
    HeapMemory,
    SystemMemory,
    NativeLibrary,
    DiskFull,
    NoAccess,
    Graphics,
    GraphicsDriver,
    NativeCrash,
    NoError,
}

impl Cause {
    /// Whether Lumen has something in the launcher to change for this cause.
    pub(crate) fn repairable(self) -> bool {
        !matches!(self, Self::DiskFull | Self::NoAccess | Self::Graphics | Self::GraphicsDriver
            | Self::NativeCrash | Self::NoError | Self::SystemMemory)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Finding {
    pub cause: Cause,
    /// The mod, file, option or library to look at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Its file name in the mods folder, or a path inside the game folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// A version or another short value from the message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Lines copied from the loader.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
}

impl Finding {
    fn new(cause: Cause) -> Self {
        Self { cause, subject: None, file: None, detail: None, items: Vec::new() }
    }
    fn about(cause: Cause, subject: impl Into<String>) -> Self {
        Self { subject: Some(clip(&subject.into(), 160)), ..Self::new(cause) }
    }
    fn of_mod(cause: Cause, owner: &ModFile) -> Self {
        let found = Self::about(cause, owner.name.clone());
        if owner.file.is_empty() { found } else { found.in_file(&owner.file) }
    }
    fn in_file(mut self, file: &str) -> Self {
        self.file = Some(clip(file, 160));
        self
    }
    fn detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail.map(|text| clip(&text, 160));
        self
    }
    fn items(mut self, items: Vec<String>) -> Self {
        self.items = items.into_iter().map(|line| clip(&line, 400)).take(8).collect();
        self
    }
    /// The same finding for Lumen and for a saved report. A Java argument can hold
    /// a folder or a key, so it goes out without its value.
    pub(crate) fn shared(&self, values: &ArgumentValues) -> Self {
        let safe = |text: &String| values.leave_out(text);
        let name = |option: &String| option_name(option).to_owned();
        Self {
            cause: self.cause,
            subject: if self.cause == Cause::JavaOption { self.subject.as_ref().map(name) } else { self.subject.as_ref().map(safe) },
            file: self.file.as_ref().map(safe),
            detail: self.detail.as_ref().map(safe),
            items: self.items.iter().map(safe).collect(),
        }
    }
    /// The text that explains it, in `library:diagnosis`. A text only names what is known here.
    pub(crate) fn topic(&self) -> String {
        let (subject, detail) = (self.subject.is_some(), self.detail.is_some());
        match self.cause {
            Cause::LoaderVersion if !detail => "loaderAdvice".into(),
            Cause::JavaTooOld if !detail => "java".into(),
            Cause::JavaTooOld if !subject => "javaTooOldPlain".into(),
            Cause::HeapMemory if subject => "heapMemoryMod".into(),
            Cause::NativeCrash if !subject => "nativeCrashPlain".into(),
            cause => serde_json::to_value(cause).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default(),
        }
    }
    pub(crate) fn fill(&self, text: &str) -> String {
        [("{{subject}}", &self.subject), ("{{file}}", &self.file), ("{{detail}}", &self.detail)].into_iter()
            .fold(text.to_owned(), |text, (mark, value)| text.replace(mark, value.as_deref().unwrap_or_default()))
    }
    /// The file to look for, unless the text already names it.
    pub(crate) fn other_file(&self) -> Option<&str> {
        self.file.as_deref().filter(|file| self.cause != Cause::BrokenConfig && self.subject.as_deref() != Some(file))
    }
}

/// Text of the session that ended, without anything from earlier starts.
/// Credentials are masked already: a finding copies from it and shortens what it copies.
#[derive(Default)]
pub(crate) struct Evidence<'a> {
    /// The crash report, if this session wrote one.
    pub report: &'a str,
    /// The session's part of latest.log.
    pub log: &'a str,
    /// What Java itself printed.
    pub output: &'a str,
    /// The readable part of hs_err_pid*.log.
    pub native: &'a str,
    /// The instance's Java arguments.
    pub jvm_arguments: &'a str,
    /// The instance's loader, such as `neoforge`. Empty when it is not known.
    pub loader: &'a str,
}

pub(crate) fn find(evidence: &Evidence, game: &Path) -> Option<Finding> {
    let mods = Mods::new(game);
    let report = failure_part(evidence.report);
    // Java prints the head of its crash file as well, and not always writes the file.
    let native = if evidence.native.is_empty() { &native_excerpt(java_words(evidence.output)) } else { evidence.native };
    if let Some(found) = java_refused(evidence.output, evidence.jvm_arguments)
        .or_else(|| native_crash(native, &mods))
    {
        return Some(found);
    }
    let (log, output) = (without_chat(evidence.log), without_chat(evidence.output));
    let fatal = fatal_part(&log);
    // A loader that stops before the log exists speaks only here.
    let output = fatal_part(&output);
    let mixin = failed_mixin(evidence.log);
    let texts = || [report, fatal, output, mixin].into_iter().filter(|text| !text.is_empty());
    // A report can blame a mod in general while the log says what stopped it.
    let found = texts().find_map(|text| {
            // A later warning can be about an optional mod or a different write during shutdown.
            let record = same_record(text);
            let told = format!("{record}{}", without_warnings(&text[record.len()..]));
            loader_message(&told, &mods).or_else(|| surroundings(text, &told, evidence.jvm_arguments, &mods, game))
        })
        .or_else(|| texts().find_map(|text| {
            let blamed = |text: &str| mismatch(text, evidence.loader, &mods).or_else(|| forge_failure(text, &mods)).or_else(|| code(text, &mods, game));
            // The record that ended the game comes first. What fails after it, while the game closes,
            // is another matter, and a whole report leaves nothing to add.
            let record = same_record(text);
            blamed(record).or_else(|| (record.len() < text.len() && !record.contains(WALKTHROUGH))
                .then(|| blamed(&without_warnings(&text[record.len()..]))).flatten())
        }))
        // An I/O error reported only in a later warning is still useful if nothing explains the crash.
        .or_else(|| texts().filter(|text| has_any(text, &WARNINGS))
            .find_map(|text| disk_full(text).or_else(|| denied(text, game))))
        .or_else(|| texts().find_map(|text| missing_mod_warnings(text, &mods)));
    if found.is_some() { return found; }
    let silent = [report, fatal, output, mixin, native].iter().all(|text| text.is_empty()) && quiet_end(&log);
    if !silent { return None; }
    // A half-downloaded JAR can stop a loader without a word.
    if let Some(name) = mods.broken() { return Some(damaged(name)); }
    (evidence.log.lines().count() >= 6).then(|| Finding::new(Cause::NoError))
}

/// The lines of an hs_err file that describe the fault.
pub(crate) fn native_excerpt(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut frames = false;
    for line in text.lines() {
        if line.starts_with("Native frames:") || line.starts_with("Java frames:") { frames = true; }
        if line.trim().is_empty() { frames = false; }
        let header = line.starts_with('#') && line.len() > 1 && !line.contains("bug report") && !line.contains("bugreport");
        if frames || header || line.starts_with("Current thread") || line.starts_with("siginfo:") || (line.is_empty() && out.last().is_some_and(|last| !last.is_empty())) {
            out.push(line.trim_end());
        }
        if out.len() >= 120 { break; }
    }
    out.join("\n").trim().to_owned()
}

/// What the output adds to a log: Java's own words, or a failure that never reached the log.
/// Loaders repeat everything else there.
pub(crate) fn beside_log<'a>(log: &str, output: &'a str) -> &'a str {
    let (own, failure) = (java_words(output), fatal_part(output));
    if !own.is_empty() { return own; }
    // The lines that report the failure. The record before them is in the log as well.
    let mut told: Vec<_> = failure.lines().filter(|line| FATAL.iter().any(|mark| line.contains(mark))).collect();
    if told.is_empty() { told.push(first_line(failure)); }
    // The same record carries another time in the log.
    let known = |line: &&str| log.contains(line.rsplit("]: ").next().unwrap_or_default());
    if told.iter().all(known) { "" } else { failure }
}

/// From the first line Java's own launcher wrote.
pub(crate) fn java_words(output: &str) -> &str {
    let mut at = 0;
    for line in output.split_inclusive('\n') {
        if java_message(line) || line.starts_with("# A fatal error has been detected") || line.starts_with("Unrecognized ") {
            return output[at..].trim_end();
        }
        at += line.len();
    }
    ""
}

// ---------------------------------------------------------------- the text

/// One line of at most `limit` characters.
fn clip(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit { return text; }
    let mut short: String = text.chars().take(limit).collect();
    short.push('…');
    short
}

/// Hardware and version lists follow this heading and name plenty of innocent things.
fn failure_part(report: &str) -> &str {
    report.split("-- System Details --").next().unwrap_or_default()
}

/// A line that starts a log record, not a stack frame or a wrapped message.
fn starts_record(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('[') else { return false };
    // Without a timestamp the thread and level can be the only bracketed prefix.
    rest.contains("] ") || rest.split_once("]:").and_then(|(prefix, _)| prefix.rsplit_once('/'))
        .is_some_and(|(_, level)| matches!(level, "TRACE" | "DEBUG" | "INFO" | "WARN" | "WARNING" | "ERROR" | "FATAL"))
}

const FATAL: [&str; 18] = [
    "Minecraft has crashed!", "Incompatible mods found!", "Unreported exception thrown!",
    "Encountered an unexpected exception", "xception in thread \"main\"", "xception in thread \"Render thread\"",
    "xception in thread \"Server thread\"",
    "Game crashed!", "---- Minecraft Crash Report ----", "Failed to create window", "]: Out of memory",
    "Failed to start the minecraft server", "Failed to start Minecraft", "Missing or unsupported mandatory dependencies",
    "Mod resolution failed", "Mod resolution encountered an incompatible mod set", "Found duplicate mods",
    "The game failed to start because",
];

/// A log without what players and servers write and what commands answer: that can contain any words.
pub(crate) fn without_chat(log: &str) -> String {
    let mut chat = false;
    log.split_inclusive('\n').filter(|line| {
        if starts_record(line) { chat = line.contains("[CHAT] ") || (line.contains("[Server thread/INFO") && !line.contains("]: [STD")); }
        // The game and Java write to the same output without a time or a name in front.
        else if unmarked_failure(line) { chat = false; }
        !chat
    }).collect()
}

/// From the record that reports the end of the game to the end of the log.
fn fatal_part(log: &str) -> &str {
    let Some(start) = failure_start(log) else { return "" };
    let part = failure_part(&log[start..]);
    // Java names the reason only once, when the class is first loaded. Every later use says just this.
    if part.contains("Could not initialize class ") {
        let before = &log[..start];
        if let Some(at) = before.find("ExceptionInInitializerError") {
            return failure_part(&log[before[..at].rfind("\n[").map_or(0, |i| i + 1)..]);
        }
    }
    part
}

/// The first such record counts: everything after it is a consequence.
fn failure_start(log: &str) -> Option<usize> {
    let mut at = 0;
    let mut record = 0;
    for line in log.split_inclusive('\n') {
        if starts_record(line) { record = at; }
        if FATAL.iter().any(|mark| line.contains(mark)) || java_message(line) {
            return Some(record);
        }
        at += line.len();
    }
    // A stack trace with nothing after it is the last thing the game did.
    let last = log.trim_end().rfind("\n[").map_or(0, |i| i + 1);
    let tail = &log[last..];
    (tail.contains("\n\tat ") && has_any(tail, &["/ERROR]", "Exception in thread \""])).then_some(last)
}

/// Up to the next log record.
fn same_record(text: &str) -> &str {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if at > 0 && starts_record(line) { return &text[..at]; }
        at += line.len();
    }
    text
}

/// The start of a failure that carries no time and no name.
fn unmarked_failure(line: &str) -> bool {
    java_message(line) || ["#@!@# ", "Game crashed!", "Exception in thread \"", "---- Minecraft Crash Report ----"].iter().any(|own| line.starts_with(own))
}

const WARNINGS: [&str; 2] = ["/WARN]", "/WARNING]"];

/// The game goes on after a warning. Its record can be many lines long.
fn without_warnings(log: &str) -> String {
    let mut warning = false;
    log.split_inclusive('\n').filter(|line| {
        if starts_record(line) { warning = has_any(line, &WARNINGS); }
        else if unmarked_failure(line) { warning = false; }
        !warning
    }).collect()
}

/// A required mixin that fails takes its class away. What the game says later
/// about the missing class does not name the mod, and it may say nothing.
fn failed_mixin(log: &str) -> &str {
    log.lines().rev().find(|line| line.contains("Mixin apply ") && has_any(line, &["/FATAL]", "/ERROR]"]))
        .and_then(|line| log.rfind(line)).map(|at| &log[at..])
        // The game came up all the same, so something else ended it.
        .filter(|rest| !has_any(rest, &["Sound engine started", "OpenAL initialized", " joined the game", "Time elapsed: "]))
        .unwrap_or_default()
}

fn java_message(line: &str) -> bool {
    line.starts_with("Error: ") || line.starts_with("Error occurred during initialization of VM")
}

/// Nothing near the end of the log looks like a problem.
fn quiet_end(log: &str) -> bool {
    !log.lines().rev().filter(|line| !line.trim().is_empty()).take(12)
        .any(|line| line.starts_with("\tat ") || has_any(line, &["/ERROR]", "/FATAL]", "Exception", "Error: ", "Error loading"]))
}

fn after<'a>(text: &'a str, mark: &str) -> Option<&'a str> {
    text.find(mark).map(|i| &text[i + mark.len()..])
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = after(text, start)?;
    Some(rest[..rest.find(end)?].trim()).filter(|found| !found.is_empty() && !found.contains('\n'))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default().trim()
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '+')))
        .map(|word| word.trim_matches('.')).filter(|word| !word.is_empty())
}

/// Minecraft's colour codes end up in Forge's messages.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '§' { chars.next(); } else { out.push(ch); }
    }
    out.trim().to_owned()
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path).trim()
}

/// A path from a log that cannot lead out of the folder it belongs to.
fn stays_inside(path: &str) -> bool {
    path.split(['/', '\\']).all(|part| !matches!(part, "" | "." | "..") && !part.contains(':'))
}

fn has_any(text: &str, marks: &[&str]) -> bool {
    marks.iter().any(|mark| text.contains(mark))
}

// ---------------------------------------------------------------- the mods folder

/// `file` is empty for a mod inside another mod's JAR.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ModFile { ids: Vec<String>, name: String, file: String, several: bool }

/// Classes and their packages are kept as hashes: a large pack has hundreds of thousands.
struct Jar { info: ModFile, classes: HashSet<u64>, entries: HashSet<String> }

impl Jar {
    fn read(file: &str, path: &Path) -> Option<Self> {
        let stat = std::fs::symlink_metadata(path).ok()?;
        let zip = open_jar(path)?;
        let (mut classes, mut entries, mut others) = (HashSet::new(), HashSet::new(), 0);
        for name in zip.file_names().flatten() {
            if let Some(class) = name.strip_suffix(".class") {
                classes.insert(class_key(class));
                if let Some(end) = class.rfind('/') { classes.insert(class_key(&class[..=end])); }
            // Mixin files are at the top or in a folder of their own. Create's `mixing` recipes are neither.
            } else if name.ends_with(".json") {
                let mixin = name.contains("mixin") && name.replace("mixing", "").contains("mixin");
                if entries.len() < 4096 && (mixin || (!name.contains('/') && others < 256)) {
                    others += usize::from(!mixin);
                    entries.insert(name.to_string());
                }
            }
        }
        let info = match cached_metadata_from(path, &stat, || Some(zip)) {
            Some(meta) => ModFile { ids: meta.ids(), name: meta.name().to_owned(), file: file.to_owned(), several: meta.several() },
            None => ModFile { ids: Vec::new(), name: file.to_owned(), file: file.to_owned(), several: false },
        };
        Some(Self { info, classes, entries })
    }
}

fn class_key(path: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

/// Opened only when a rule needs to know which JAR a class or an ID belongs to.
/// Links are not followed: what they lead to is not this instance's.
struct Mods { directory: Option<PathBuf>, jars: OnceCell<Vec<Jar>> }

impl Mods {
    fn new(game: &Path) -> Self {
        Self { directory: safe_join(game, "mods").ok(), jars: OnceCell::new() }
    }

    fn paths(&self) -> Vec<(String, PathBuf)> {
        let Some(entries) = self.directory.as_ref().and_then(|path| std::fs::read_dir(path).ok()) else { return Vec::new() };
        let mut found: Vec<_> = entries.flatten()
            .filter(|entry| entry.metadata().is_ok_and(|meta| meta.is_file() && !linked(&meta)))
            .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
            .filter(|(name, _)| name.to_ascii_lowercase().ends_with(".jar"))
            .take(2000).collect();
        found.sort();
        found
    }

    fn jars(&self) -> &[Jar] {
        self.jars.get_or_init(|| {
            // Several at a time: a large pack has hundreds, and someone is waiting for the answer.
            let (paths, next) = (self.paths(), AtomicUsize::new(0));
            let read = || std::iter::from_fn(|| paths.get(next.fetch_add(1, Ordering::Relaxed)))
                .filter_map(|(file, path)| Jar::read(file, path)).collect::<Vec<_>>();
            let workers = std::thread::available_parallelism().map_or(2, |count| count.get().min(8));
            std::thread::scope(|scope| {
                // This thread reads as well, so it still works when Windows has no more to give.
                let others: Vec<_> = (1..workers).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, read).ok()).collect();
                let mut jars = read();
                for other in others { jars.extend(other.join().unwrap_or_default()); }
                jars
            })
        })
    }

    /// The only JAR that matches. Two owners would make the name a guess.
    fn only(&self, matches: impl Fn(&Jar) -> bool) -> Option<&ModFile> {
        let mut found = self.jars().iter().filter(|jar| matches(jar));
        let first = found.next()?;
        found.next().is_none().then_some(&first.info)
    }
    fn by_id(&self, id: &str) -> Option<ModFile> {
        let mut found = self.only(|jar| jar.info.ids.iter().any(|own| own == id))?.clone();
        // One JAR can hold several mods, and only the name of the first is known here.
        if found.several && found.ids.first().is_some_and(|first| first != id) { found.name = id.to_owned(); }
        Some(found)
    }
    fn has_class(&self, class: &str) -> bool {
        let key = class_key(&class.replace('.', "/"));
        self.jars().iter().any(|jar| jar.classes.contains(&key))
    }
    fn by_class(&self, class: &str) -> Option<&ModFile> {
        // A lambda's class is in no JAR. It belongs to the class around it.
        let class = if self.has_class(class) { class } else { class.split('$').next()? };
        let key = class_key(&class.replace('.', "/"));
        self.only(|jar| jar.classes.contains(&key))
    }
    /// For a class that no JAR has: the one whose package it would be in.
    fn by_package(&self, class: &str) -> Option<&ModFile> {
        let key = class_key(&(class.rsplit_once('.')?.0.replace('.', "/") + "/"));
        self.only(|jar| jar.classes.contains(&key))
    }
    fn by_file(&self, name: &str) -> Option<&ModFile> {
        self.only(|jar| jar.info.file.eq_ignore_ascii_case(name))
    }
    fn by_entry(&self, name: &str) -> Option<&ModFile> {
        self.only(|jar| jar.entries.contains(name))
    }
    fn has_entry(&self, name: &str) -> bool {
        self.jars().iter().any(|jar| jar.entries.contains(name))
    }
    /// The mod's own name when its file is here, otherwise the ID from the message.
    fn named(&self, cause: Cause, id: &str) -> Finding {
        Finding::of_mod(cause, &self.known(id))
    }
    fn known(&self, id: &str) -> ModFile {
        self.by_id(id).unwrap_or_else(|| ModFile { ids: vec![id.to_owned()], name: id.to_owned(), file: String::new(), several: false })
    }

    /// Whether this JAR is here and its content is wrong. One that cannot be opened may be whole.
    fn is_damaged(&self, name: &str) -> bool {
        let Some((_, path)) = self.paths().into_iter().find(|(file, _)| file.eq_ignore_ascii_case(name)) else { return false };
        let Ok(file) = std::fs::File::open(path) else { return false };
        let mut zip = match zip::ZipArchive::new(file) {
            Ok(zip) => zip,
            Err(error) => return damage(&error),
        };
        let mut left = 256 << 20;
        !(0..zip.len()).all(|i| match zip.by_index(i) {
            Ok(entry) => match std::io::copy(&mut entry.take(left), &mut std::io::sink()) {
                Ok(read) => { left -= read; true }
                Err(error) => error.raw_os_error().is_some(),
            },
            Err(error) => !damage(&error),
        })
    }

    /// JARs that open as files but are not complete archives.
    fn broken(&self) -> Option<String> {
        self.paths().into_iter().find(|(_, path)| {
            std::fs::File::open(path).is_ok_and(|file| zip::ZipArchive::new(file).is_err_and(|error| damage(&error)))
        }).map(|(name, _)| name)
    }
}

/// The content is wrong. An error from Windows, such as a file in use, says nothing about it.
fn damage(error: &zip::result::ZipError) -> bool {
    match error {
        zip::result::ZipError::InvalidArchive(_) => true,
        zip::result::ZipError::Io(error) => error.raw_os_error().is_none(),
        _ => false,
    }
}

// ---------------------------------------------------------------- Java

fn own_arguments(arguments: &str) -> impl Iterator<Item = &str> {
    arguments.split_whitespace().map(|word| word.trim_matches(['"', '\'']))
}

/// The player's own argument that contains `part`. A log chooses that part, so
/// only arguments that start like `kind` count: others can hold anything.
fn own_option(arguments: &str, kind: &[&str], part: &str) -> Option<String> {
    own_arguments(arguments)
        .find(|word| kind.iter().any(|start| word.starts_with(start)) && word.contains(part)).map(str::to_owned)
}

/// An argument without its value. A size after `-XX:` says nothing private and helps.
fn option_name(option: &str) -> &str {
    let value = match option.strip_prefix("-XX:") {
        Some(rest) => rest.find('=').map(|at| at + 4),
        None => option.find(['=', ':']).filter(|_| option.starts_with('-')),
    };
    let size = |text: &str| {
        let digits = text.trim_end_matches(['k', 'K', 'm', 'M', 'g', 'G', 't', 'T']);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    match value {
        Some(at) if !(option.starts_with("-XX:") && size(&option[at + 1..])) => &option[..at],
        _ => option,
    }
}

/// The values of the player's Java arguments, which Java and the game may repeat.
pub(crate) struct ArgumentValues(Vec<(String, String)>);

impl ArgumentValues {
    pub(crate) fn of(arguments: &str) -> Self {
        let mut told = Vec::new();
        // A text may have its credentials and profile folder masked already.
        for arguments in [arguments, &crate::redaction::redact(arguments)] {
            let own = crate::jvm_arguments::custom_jvm_arguments(arguments)
                .unwrap_or_else(|_| own_arguments(arguments).map(str::to_owned).collect());
            // Module options hold package names, which every stack trace repeats.
            for option in own.iter().filter(|option| option.starts_with('-') && !option.starts_with("--add-")) {
                let name = option_name(option);
                let value = option[name.len()..].trim_start_matches(['=', ':']);
                if value.is_empty() { continue; }
                told.push((option.clone(), name.to_owned()));
                // Plain words, such as the ID of a mod, stay: without them a log explains nothing.
                let agent = option.starts_with("-javaagent:") || option.starts_with("-agent");
                let lower = name.to_ascii_lowercase();
                let secret = has_any(&lower, &["key", "token", "secret", "pass", "pwd", "auth", "credential"]);
                let private = |part: &&str| (part.len() > 3 && part.contains(['\\', '/']))
                    || (secret && part.len() > 3 && !matches!(*part, "true" | "false"))
                    || (part.chars().count() >= 8 && (agent || part.contains(|ch: char| ch.is_ascii_digit())));
                let parts = std::iter::once(value).chain(value.split(['=', ',', ';'])).filter(private);
                told.extend(parts.map(|part| (part.to_owned(), "…".to_owned())));
            }
        }
        Self(told)
    }

    pub(crate) fn leave_out(&self, text: &str) -> String {
        let text = self.0.iter().fold(text.to_owned(), |text, (value, instead)| text.replace(value.as_str(), instead));
        // Java repeats what it refuses, and the player may have changed the arguments since.
        let refused = |line: &str| {
            let (mark, rest) = ["Unrecognized option: ", "Unrecognized VM option '", "Improperly specified VM option '", "Error opening zip file or JAR manifest missing : "]
                .into_iter().find_map(|mark| line.strip_prefix(mark).map(|rest| (mark, rest)))?;
            let (told, end) = rest.split_at(rest.trim_end().trim_end_matches('\'').len());
            let name = if mark.starts_with("Error") { "…" } else { told.split(['=', ':']).next().unwrap_or_default() };
            Some(format!("{mark}{name}{end}"))
        };
        text.split_inclusive('\n').map(|line| refused(line).unwrap_or_else(|| line.to_owned())).collect()
    }
}

/// Java stopped before the game's own code ran.
fn java_refused(output: &str, arguments: &str) -> Option<Finding> {
    let option = |text: &str| Finding::about(Cause::JavaOption, text);
    for line in output.lines().map(str::trim) {
        for mark in ["Unrecognized VM option '", "Improperly specified VM option '", "Missing +/- setting for VM option '"] {
            if let Some(name) = between(line, mark, "'") {
                // The player wrote it with a sign, which Java leaves out.
                let own = own_arguments(arguments).find(|word| word.strip_prefix("-XX:").is_some_and(|rest| rest.trim_start_matches(['+', '-']) == name));
                return Some(option(&own.map_or_else(|| format!("-XX:{name}"), str::to_owned)));
            }
        }
        if let Some(name) = line.strip_prefix("Unrecognized option: ") { return Some(option(name)); }
        if let Some(name) = line.strip_prefix("Option ").and_then(|rest| rest.strip_suffix(" not supported")) {
            return Some(option(name));
        }
        if let Some(value) = line.strip_prefix("Invalid maximum heap size: ").or_else(|| line.strip_prefix("Invalid initial heap size: ")) {
            // A 32-bit Java cannot address the size the launcher asks for.
            return Some(option(value).detail(Some(line.to_owned())));
        }
        if has_any(line, &["Too small maximum heap", "Too small initial heap", "Initial heap size set to a larger value than the maximum heap size",
            "Conflicting collector combinations in option list", "Multiple garbage collectors selected"])
        {
            return Some(option(line));
        }
        if line.contains("Could not reserve enough space") {
            return Some(Finding::new(Cause::SystemMemory).detail(Some(line.to_owned())));
        }
    }
    None
}

fn java_of_class(version: &str) -> Option<u32> {
    version.split('.').next()?.trim().parse::<u32>().ok()?.checked_sub(44).filter(|java| (5..100).contains(java))
}

const DRIVERS: [&str; 12] = ["nvoglv", "nvwgf2", "nvgpucomp", "atio6axx", "atioglxx", "atig6", "amdxx", "ig4icd",
    "ig7icd", "ig9icd", "igxelp", "igd10"];

fn native_crash(native: &str, mods: &Mods) -> Option<Finding> {
    if !native.contains("Java Runtime Environment") && !native.contains("Problematic frame:") { return None; }
    if native.contains("There is insufficient memory for the Java Runtime Environment") {
        return Some(Finding::new(Cause::SystemMemory));
    }
    let frame = after(native, "Problematic frame:").and_then(|rest| rest.lines().map(|line| line.trim_start_matches('#').trim())
        .find(|line| !line.is_empty())).unwrap_or_default();
    let library = between(frame, "[", "+").or_else(|| between(frame, "[", "]")).unwrap_or_default();
    let lower = library.to_ascii_lowercase();
    if DRIVERS.iter().any(|driver| lower.starts_with(driver)) || (lower.starts_with("ig") && lower.contains("icd")) {
        return Some(Finding::about(Cause::GraphicsDriver, library));
    }
    // The innermost Java frames say who called into native code.
    let frames = after(native, "Java frames:").unwrap_or_default().lines().skip(1)
        .take_while(|line| line.starts_with(['j', 'J', 'v'])).filter_map(|line| {
            // j  me.example.Tables.write()V+29    or    J 812 c2 me.example.Tables.write()V (9 bytes)
            let call = line.split_whitespace().find(|word| word.contains('(') && word.contains('.'))?;
            Some(Frame::of(call.split('(').next()?, None))
        });
    if let Some((owner, sure)) = blame(frames, mods) {
        return Some(Finding::of_mod(if sure { Cause::ModFailed } else { Cause::ModSuspected }, &owner));
    }
    // Java's own and Windows' libraries are where it fell, not why.
    let own = ["jvm.", "ntdll.", "kernelbase.", "ucrtbase.", "libjvm.", "libc."].iter().any(|name| lower.starts_with(name));
    Some(if own || library.is_empty() { Finding::new(Cause::NativeCrash) } else { Finding::about(Cause::NativeCrash, library) })
}

// ---------------------------------------------------------------- the loader's own messages

fn is_fabric_api(word: &str) -> bool {
    let module = |rest: &str| rest.rsplit_once("-v").is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    word == "fabric" || word == "fabric-api" || word == "fabric-api-base" || word.strip_prefix("fabric-").is_some_and(module)
}

/// Lists under each heading of a Fabric or Quilt message. The headings are
/// translated, their order is not: what to do comes before the reasons.
fn bullet_lists(text: &str) -> Vec<Vec<String>> {
    let mut lists: Vec<Vec<String>> = Vec::new();
    let mut open = false;
    for line in text.lines().skip(1) {
        if line.trim_start().starts_with("at ") || starts_record(line) { break; }
        let body = line.trim_start();
        let Some(item) = body.strip_prefix("- ") else { open = false; continue; };
        let depth = line[..line.len() - body.len()].chars().filter(|ch| *ch == '\t').count();
        if !open { lists.push(Vec::new()); open = true; }
        let Some(list) = lists.last_mut() else { break };
        match list.last_mut() {
            // What the line above asks for. It stays apart from it, see `first_line`.
            Some(previous) if depth > 1 => { previous.push('\n'); previous.push_str(item.trim()); }
            _ => list.push(item.trim().to_owned()),
        }
    }
    lists
}

fn loader_message(text: &str, mods: &Mods) -> Option<Finding> {
    fabric_message(text).or_else(|| forge_message(text, mods)).or_else(|| old_forge_message(text)).or_else(|| broken_jar(text, mods))
}

fn fabric_message(text: &str) -> Option<Finding> {
    let start = ["Some of your mods are incompatible with the game or each other", "Mod resolution encountered an incompatible mod set",
        "Incompatible mods found!", "ModResolutionException: ", "Mod resolution failed"].iter().filter_map(|mark| text.find(mark)).min()?;
    // Only the block with the lists; a wrapped exception can repeat it.
    let mut lists = bullet_lists(&text[start..]);
    let mut rest = &text[start..];
    for _ in 0..8 {
        if !lists.is_empty() { break; }
        let Some(next) = rest.find("FormattedException: ").or_else(|| rest.find("ModResolutionException: ")) else { break };
        rest = &rest[next + 20..];
        lists = bullet_lists(rest);
    }
    let list = lists.first().cloned().or_else(|| {
        // Fabric Loader 0.11 and older wrote one sentence.
        let line = first_line(after(&text[start..], "ModResolutionException: ")?);
        has_any(line, &["requires", "conflicts with", "Could not find required mod", "Duplicate"]).then(|| vec![line.to_owned()])
    })?;
    // A path belongs to a file the loader wants removed.
    if list.iter().all(|item| words(first_line(item)).any(is_fabric_api) && !has_any(item, &[".jar", "conflicts with"])
        && (first_id(first_line(item)).is_none() || newer_wanted(item).is_some()))
    {
        return Some(Finding::about(Cause::FabricApi, "Fabric API").items(list));
    }
    // Players change the mod, not the game. The reasons say which mods want another version.
    if list.iter().any(|item| first_id(item).is_some_and(|(_, id)| id == "minecraft")) {
        let mut names = Vec::new();
        for item in lists.iter().skip(1).flatten().filter(|item| item.contains("(minecraft)")) {
            match first_id(item) {
                Some((name, id)) if !platform_id(id) && !is_fabric_api(id) => push_new(&mut names, name),
                Some((_, id)) if is_fabric_api(id) => push_new(&mut names, "Fabric API"),
                _ => {}
            }
        }
        if !names.is_empty() { return Some(Finding::about(Cause::WrongGameVersion, join_names(&names)).items(list)); }
    }
    if let [only] = &list[..] {
        let loader = match first_id(first_line(only)) {
            Some((_, "fabricloader")) => "Fabric Loader",
            Some((_, "quilt_loader")) => "Quilt Loader",
            _ => "",
        };
        if let Some(wanted) = newer_wanted(only).filter(|_| !loader.is_empty()) {
            return Some(Finding::about(Cause::LoaderVersion, loader).detail(Some(wanted.to_owned())).items(list));
        }
    }
    Some(Finding::new(Cause::LoaderAdvice).items(list))
}

/// The version an installed mod has to reach. A range or an older one is the loader's to explain.
fn newer_wanted(item: &str) -> Option<&str> {
    let versions: Vec<_> = words(first_line(item)).filter(|word| word.starts_with(|ch: char| ch.is_ascii_digit()) && word.contains('.')).collect();
    match versions[..] {
        [now, wanted] if numbers(wanted) > numbers(now) => Some(wanted),
        _ => None,
    }
}

/// `'Fabric API' (fabric-api)`: the first name and ID of a line, in any language.
fn first_id(item: &str) -> Option<(&str, &str)> {
    // The name can have brackets of its own, so the quote has to close right before the ID.
    let at = item.find("' (")?;
    let id = item[at + 3..].split_once(')')?.0;
    let name = &item[item[..at].find('\'')? + 1..at];
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))).then_some((name.trim(), id))
}

fn loader_name(id: &str) -> Option<&'static str> {
    match id {
        "forge" | "fml" | "javafml" => Some("Forge"),
        "neoforge" => Some("NeoForge"),
        _ => None,
    }
}

fn version_in(text: &str) -> Option<String> {
    words(text).find(|word| word.starts_with(|ch: char| ch.is_ascii_digit())).map(str::to_owned)
}

fn numbers(version: &str) -> Vec<u32> {
    version.split(|ch: char| !ch.is_ascii_digit()).filter_map(|part| part.parse().ok()).take(4).collect()
}

fn platform_id(id: &str) -> bool {
    matches!(id, "minecraft" | "forge" | "neoforge" | "java" | "fml" | "javafml")
}

fn join_names(names: &[String]) -> String {
    let mut shown = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 3 { shown.push_str(", …"); }
    shown
}

fn push_new(list: &mut Vec<String>, value: impl Into<String>) {
    let value = value.into();
    if list.len() < 64 && !value.is_empty() && !list.contains(&value) { list.push(value); }
}

/// The version in `[47.3.6,)`. No other range means "this version or newer".
fn or_newer(range: &str) -> Option<String> {
    version_in(range.trim().strip_prefix('[')?.strip_suffix(')')?.trim_end().strip_suffix(',').filter(|lowest| !lowest.contains(','))?)
}

/// Some logs put the mandatory list in separate warning records. Only consecutive
/// missing entries belong to the heading, and only after all stronger findings fail.
fn missing_mod_warnings(text: &str, mods: &Mods) -> Option<Finding> {
    // A generic startup failure can precede the loader's own error.
    let mut lines = text.lines();
    lines.find(|line| line.contains("Missing or unsupported mandatory dependencies") && !has_any(line, &WARNINGS))?;
    let entries = lines.map_while(|line| {
        if !starts_record(line) || !has_any(line, &WARNINGS) { return None; }
        let entry = line.split_once("]:")?.1.trim();
        (entry.starts_with("Mod ID: '") && entry.contains("Actual version: '[MISSING]'")).then_some(entry)
    }).collect::<Vec<_>>();
    if entries.is_empty() { return None; }
    forge_message(&entries.join("\n"), mods)
}

fn forge_message(text: &str, mods: &Mods) -> Option<Finding> {
    let (mut needs, mut items, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
    let mut loader: Option<(&'static str, Option<String>)> = None;
    // Mod ID: 'geckolib', Requested by: 'example', Expected range: '[4,)', Actual version: '[MISSING]'
    for line in text.lines() {
        let Some(id) = between(line, "Mod ID: '", "'").filter(|_| line.contains("Requested by: '")) else { continue };
        let by = between(line, "Requested by: '", "'").unwrap_or_default();
        push_new(&mut items, line.trim());
        if let Some(name) = loader_name(id) {
            let lowest = between(line, "Expected range: '", "'").and_then(or_newer);
            let now = between(line, "Actual version: '", "'").unwrap_or_default();
            loader.get_or_insert((name, lowest.filter(|lowest| numbers(lowest) > numbers(now))));
        } else if platform_id(id) { push_new(&mut wrong, by); } else { push_new(&mut needs, id); }
    }
    for (_, block) in failure_messages(text) {
        let message = plain(first_line(block));
        let now = block.lines().nth(1).map(plain).filter(|line| line.starts_with("Currently"));
        let shown = now.map_or_else(|| message.clone(), |now| format!("{message}. {now}"));
        if let Some((_, provider)) = message.split_once("needs language provider ") {
            push_new(&mut needs, provider.split([':', ' ']).next().unwrap_or_default());
            push_new(&mut items, shown);
        } else if message.contains("is present in multiple files") {
            return Some(Finding::new(Cause::DuplicateMods).items(vec![block.lines().take(4).map(plain).take_while(|line| !line.starts_with("Mod Version")).collect::<Vec<_>>().join(" ")]));
        } else if let Some((mod_name, needed)) = message.strip_prefix("Mod ").and_then(|rest| rest.split_once(" requires ")) {
            let id = needed.split_whitespace().next().unwrap_or_default();
            push_new(&mut items, shown);
            if let Some(name) = loader_name(id) {
                loader.get_or_insert((name, version_in(needed).filter(|_| needed.contains(" or above") && !has_any(needed, &["below", "between"]))));
            } else if platform_id(id) { push_new(&mut wrong, mod_name); } else { push_new(&mut needs, id); }
        }
    }
    if let Some(at) = text.find("Found duplicate mods") {
        let list: Vec<_> = text[at..].lines().skip(1).take_while(|line| line.starts_with('\t') && !line.starts_with("\tat ")).map(|line| line.trim().to_owned()).collect();
        if !list.is_empty() { return Some(Finding::new(Cause::DuplicateMods).items(list)); }
    }
    if !needs.is_empty() { return Some(Finding::about(Cause::Dependencies, join_names(&needs)).items(items)); }
    if let Some((name, version)) = loader.filter(|_| wrong.is_empty()) {
        return Some(match version {
            Some(_) => Finding::about(Cause::LoaderVersion, name).detail(version),
            None => Finding::new(Cause::LoaderAdvice),
        }.items(items));
    }
    if !wrong.is_empty() {
        let names: Vec<_> = wrong.iter().map(|id| mods.by_id(id).map_or(id.clone(), |owner| owner.name)).collect();
        return Some(Finding::about(Cause::WrongGameVersion, join_names(&names)).items(items));
    }
    None
}

/// Each `Failure message:` of a Forge report, with the lines before it since the last one.
fn failure_messages(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let (before, block) = rest.split_once("Failure message: ")?;
        rest = &block[block.find('\n').unwrap_or(block.len())..];
        Some((before, block))
    })
}

/// Forge says only that a mod failed to load. What stopped it, if the text has that, says more.
fn forge_failure(text: &str, mods: &Mods) -> Option<Finding> {
    failure_messages(text).take(64).find_map(|(before, block)| {
        let message = plain(first_line(block));
        if message.is_empty() { return None; }
        let jar = before.rfind("Mod File: ").or_else(|| before.rfind("Mod file: ")).map(|i| file_name(first_line(&before[i + 10..])).to_owned()).filter(|name| name.ends_with(".jar"));
        let id = message.split_once(" (").and_then(|(_, rest)| rest.split_once(')')).map(|(id, _)| id);
        let owner = id.and_then(|id| mods.by_id(id)).or_else(|| mods.by_file(jar.as_deref()?).cloned());
        let name = message.split(" (").next().filter(|name| id.is_some() && name.len() < 60);
        Some(match (owner, jar) {
            (Some(owner), _) => Finding::of_mod(Cause::ModFailed, &owner),
            (None, Some(jar)) => Finding::about(Cause::ModFailed, name.unwrap_or(&jar)).in_file(&jar),
            (None, None) => Finding::about(Cause::ModFailed, name?),
        }.items(vec![message.clone()]))
    })
}

/// Minecraft 1.12 and older.
fn old_forge_message(text: &str) -> Option<Finding> {
    if let Some(rest) = after(text, "MissingModsException: ") {
        let line = plain(first_line(rest));
        let list = line.split_once(" requires ").map(|(_, list)| list.trim().trim_start_matches('[')).unwrap_or(&line);
        let mut needs = Vec::new();
        for part in list.split(", ") {
            let id = part.split('@').next().unwrap_or_default().trim().trim_matches(['[', ']']);
            if id.starts_with(|ch: char| ch.is_ascii_alphabetic()) && !id.contains(' ') { push_new(&mut needs, id); }
        }
        if !needs.is_empty() { return Some(Finding::about(Cause::Dependencies, join_names(&needs)).items(vec![line])); }
    }
    let at = text.find("DuplicateModsFoundException")?;
    let list: Vec<_> = text[at..].lines().filter(|line| line.contains(".jar") && line.contains(" : ") && !line.contains("at "))
        .take(8).map(|line| match line.split_once(" : ") {
            Some((id, path)) => format!("{}: {}", id.trim(), file_name(path)),
            None => line.trim().to_owned(),
        }).collect();
    Some(Finding::new(Cause::DuplicateMods).items(list))
}

fn damaged(name: String) -> Finding {
    Finding::about(Cause::BrokenJar, name.as_str()).in_file(&name)
}

fn broken_jar(text: &str, mods: &Mods) -> Option<Finding> {
    const ARCHIVE: [&str; 4] = ["ZipException", "zip END header not found", "invalid LOC header", "invalid CEN header"];
    // The file and the error have to be in one message. A log can hold several.
    let analyzed = text.find("Error analyzing [").map(|at| same_record(&text[at..]))
        .filter(|part| has_any(part, &ARCHIVE) || part.contains("EOFException"));
    let path = analyzed.and_then(|part| between(part, "[", "]")).or_else(|| text.lines().filter(|line| has_any(line, &ARCHIVE))
        .find_map(|line| {
            let end = line.find(".jar")? + 4;
            Some(file_name(&line[..end]))
        }));
    let Some(path) = path else {
        // Forge does not say which file it could not open.
        return if has_any(text, &ARCHIVE) { mods.broken().map(damaged) } else { None };
    };
    let name = file_name(path).to_owned();
    (name.ends_with(".jar") && mods.is_damaged(&name)).then(|| damaged(name))
}

// ---------------------------------------------------------------- exceptions

const DISK_FULL: [&str; 9] = ["No space left on device", "There is not enough space on the disk", "磁盘空间不足", "磁碟空間不足",
    "ディスクに十分な空き領域がありません", "디스크 공간이 부족", "Недостаточно места на диске", "Espacio en disco insuficiente", "空间不足"];

fn disk_full(text: &str) -> Option<Finding> {
    has_any(text, &DISK_FULL).then(|| Finding::new(Cause::DiskFull))
}

/// Causes outside a mod's code: the disk, memory, Java, a settings file, the driver.
fn surroundings(text: &str, without_later_warnings: &str, arguments: &str, mods: &Mods, game: &Path) -> Option<Finding> {
    if let Some(found) = disk_full(without_later_warnings) { return Some(found); }
    // An impossible array is a mistake in the code that asked for it.
    if text.contains("OutOfMemoryError") && !text.contains("Requested array size exceeds VM limit") { return Some(out_of_memory(text, arguments, mods)); }
    if let Some(found) = wrong_java(text, mods) { return Some(found); }
    // A file that cannot be opened need not be damaged.
    if let Some(found) = denied(without_later_warnings, game) { return Some(found); }
    if let Some(name) = between(without_later_warnings, "Failed loading config file ", " of type ").filter(|name| stays_inside(name)) {
        let id = after(without_later_warnings, " for modid ").map(|rest| words(first_line(rest)).next().unwrap_or_default().to_owned());
        let owner = id.as_deref().map(|id| mods.known(id).name);
        let server = without_later_warnings.contains(" of type SERVER ");
        let file = if server { name.to_owned() } else { format!("config/{name}") };
        return Some(Finding::about(Cause::BrokenConfig, name).in_file(&file).detail(owner));
    }
    if let Some(found) = native_library(text, arguments) { return Some(found); }
    if has_any(text, &["GLFW error 65542", "GLFW error 65543", "The driver does not appear to support OpenGL", "Pixel format not accelerated"]) {
        return Some(Finding::new(Cause::Graphics));
    }
    None
}

/// The mod whose own code failed.
fn code(text: &str, mods: &Mods, game: &Path) -> Option<Finding> {
    if let Some(found) = mixin(text, mods) { return Some(found); }
    // Fabric: "Could not execute entrypoint stage … provided by 'id'". Forge until 1.12: "Caught exception from Name (id)".
    let entry = between(text, "provided by '", "'").or_else(|| {
        let line = first_line(after(text, "LoaderExceptionModCrash: Caught exception from ")?);
        line.rsplit_once('(').map(|(_, id)| id.trim_end_matches(')'))
    });
    if let Some(id) = entry {
        if let Some(found) = damaged_config(text, id, mods, game) { return Some(found); }
        return Some(mods.named(Cause::ModFailed, id));
    }
    if let Some((owner, sure)) = chain(text).into_iter().find_map(|part| blame(frames(part), mods)) {
        let id = owner.ids.first().map(String::as_str).unwrap_or_default();
        if let Some(found) = damaged_config(text, id, mods, game) { return Some(found); }
        // A watchdog ends a server that hangs. It saw what ran at that moment, not why.
        let sure = sure && !text.contains("ServerHangWatchdog");
        return Some(Finding::of_mod(if sure { Cause::ModFailed } else { Cause::ModSuspected }, &owner));
    }
    // Forge lists the mods whose code is in the trace. One name is a lead, five are not.
    let listed = after(text, "Suspected Mods:").or_else(|| after(text, "Suspected Mod:")).map(first_line)?;
    let id = listed.rsplit_once('(').and_then(|(_, rest)| rest.split_once(')')).map(|(id, _)| id)?;
    (listed.matches('(').count() == 1 && !platform_id(id)).then(|| mods.named(Cause::ModSuspected, id))
}

fn out_of_memory(text: &str, arguments: &str, mods: &Mods) -> Finding {
    let limited = |name: &str| own_option(arguments, &[&format!("-XX:{name}=")], "").map(|option| Finding::about(Cause::JavaOption, option));
    for (area, limit) in [("Metaspace", "MaxMetaspaceSize"), ("Compressed class space", "CompressedClassSpaceSize")] {
        if text.contains(&format!("OutOfMemoryError: {area}")) {
            // Without a limit of the player's own, the system had no more to give.
            return limited(limit).map_or_else(|| Finding::new(Cause::SystemMemory), |found| found.detail(Some(area.into())));
        }
    }
    if text.contains("direct buffer memory") || text.contains("Direct buffer memory") {
        if let Some(found) = limited("MaxDirectMemorySize") { return found.detail(Some("Direct buffer memory".into())); }
        return Finding::new(Cause::HeapMemory);
    }
    if text.contains("unable to create native thread") || text.contains("unable to create new native thread") {
        return Finding::new(Cause::SystemMemory);
    }
    // The mod that asked last is a lead, not the culprit: any mod may hold the rest.
    let start = text.find("OutOfMemoryError").unwrap_or(0);
    match blame(frames(&text[start..]), mods) {
        Some((owner, true)) => Finding::of_mod(Cause::HeapMemory, &owner),
        _ => Finding::new(Cause::HeapMemory),
    }
}

fn wrong_java(text: &str, mods: &Mods) -> Option<Finding> {
    if let Some(rest) = after(text, "UnsupportedClassVersionError: ") {
        let line = first_line(rest);
        let class = line.split_whitespace().next().unwrap_or_default().trim_end_matches(':');
        let needed = after(line, "class file version ").and_then(|v| java_of_class(v.split([')', ',']).next()?));
        let owner = between(text, "provided by '", "'").and_then(|id| mods.by_id(id)).or_else(|| mods.by_class(class).cloned());
        let found = owner.map_or_else(|| Finding::new(Cause::JavaTooOld), |owner| Finding::of_mod(Cause::JavaTooOld, &owner));
        return Some(found.detail(needed.map(|java| java.to_string())));
    }
    has_any(text, &["Unsupported class file major version", "class jdk.internal.loader.ClassLoaders$AppClassLoader cannot be cast to class java.net.URLClassLoader",
        "NoSuchFieldException: modifiers", "cannot access class sun.security.util.ManifestEntryVerifier"])
        .then(|| Finding::new(Cause::JavaTooNew))
}

fn native_library(text: &str, arguments: &str) -> Option<Finding> {
    let name = after(text, "Failed to locate library: ").map(|rest| rest.split(|ch: char| ch.is_whitespace() || ch == '[').next().unwrap_or_default())
        .or_else(|| after(text, "UnsatisfiedLinkError: no ").and_then(|rest| rest.split_whitespace().next()))
        .filter(|name| !name.is_empty())?;
    Some(match own_option(arguments, &["-Dorg.lwjgl.", "-Djava.library.path="], name) {
        Some(option) => Finding::about(Cause::JavaOption, option).detail(Some(name.to_owned())),
        None => Finding::about(Cause::NativeLibrary, name),
    })
}

/// Windows' own words for "access denied" and "in use by another program". Java puts them after the path.
const REFUSED: [&str; 14] = [" (Access is denied", " (拒绝访问", " (存取被拒", " (アクセスが拒否されました", " (액세스가 거부되었습니다", " (Acceso denegado", " (Отказано в доступе",
    " (The process cannot access the file", " (另一个程序正在使用此文件", " (由於另一個處理序正在使用檔案", " (プロセスはファイルにアクセスできません", " (다른 프로세스가 파일을 사용 중",
    " (El proceso no tiene acceso al archivo", " (Процесс не может получить доступ к файлу"];

fn denied(text: &str, game: &Path) -> Option<Finding> {
    let line = after(text, "AccessDeniedException: ").map(first_line).filter(|line| !line.is_empty())
        .or_else(|| text.lines().filter_map(|line| after(line, "FileNotFoundException: "))
            .find_map(|line| REFUSED.iter().find_map(|reason| line.find(reason)).map(|end| &line[..end])))?;
    // Two paths are separated by an arrow, a reason by a colon after a space.
    let path = line.split(" -> ").next().unwrap_or(line).trim();
    let path = path.split(": ").next().unwrap_or(path).trim();
    let inside = Path::new(path).strip_prefix(game).ok().map(|rest| rest.to_string_lossy().replace('\\', "/")).filter(|rest| stays_inside(rest));
    let shown = inside.unwrap_or_else(|| file_name(path).to_owned());
    Some(Finding::about(Cause::NoAccess, shown.as_str()).in_file(&shown))
}

/// Two parts whose versions do not belong together: a mod wants what the loader, Fabric API or
/// another mod does not have. Minecraft is left out: another mod may have changed its class.
fn mismatch(text: &str, loader: &str, mods: &Mods) -> Option<Finding> {
    let record = same_record(text);
    // A class can be there and still not load: a mixin broke it, or it belongs to the other side.
    if has_any(record, &MIXIN) || has_any(record, &[" for invalid side ", " for invalid dist ", " in environment type "]) { return None; }
    let lines: Vec<&str> = record.lines().map(str::trim_start).collect();
    let errors = lines.iter().enumerate().filter_map(|(at, line)| {
        let line = line.strip_prefix("Exception message: ").or_else(|| line.strip_prefix("Caused by: ")).unwrap_or(line);
        let (error, told) = line.strip_prefix("java.lang.")?.split_once(": ")?;
        matches!(error, "NoSuchMethodError" | "NoSuchFieldError" | "NoClassDefFoundError" | "AbstractMethodError").then_some((at, error, told))
    });
    // A log can repeat one error thousands of times.
    errors.take(20).find_map(|(at, error, told)| {
        // Java throws these in the frame that made the call.
        let caller = || {
            let next = lines.get(at + 1).filter(|next| **next != "Stacktrace:").or_else(|| lines.get(at + 2))?;
            owner_of(&frames(next).next()?, mods)
        };
        let (behind, class) = match error {
            // 'void a.b.Owner.method(int)', and until Java 9 a.b.Owner.method(I)V
            "NoSuchMethodError" => (caller()?, told.trim_start_matches('\'').split('(').next()?.split_whitespace().last()?.rsplit_once('.')?.0.to_owned()),
            "NoSuchFieldError" => (caller()?, between(told, "Class ", " does not have member field")?.to_owned()),
            "NoClassDefFoundError" => (caller()?, told.split_whitespace().next().filter(|class| class.contains('/'))?.replace('/', ".")),
            // The caller is right here. The receiver lacks what the interface asks for by now.
            "AbstractMethodError" => (mods.by_class(between(told, "Receiver class ", " does not define")?)?.clone(),
                told.rsplit_once(" of interface ").or_else(|| told.rsplit_once(" of abstract class "))?.1.trim_end().trim_end_matches('.').to_owned()),
            _ => return None,
        };
        // The class is there, so its version is not what kept it from loading.
        if error == "NoClassDefFoundError" && mods.has_class(&class) { return None; }
        let name = |owner: &ModFile| owner.name.clone();
        let other = match loader {
            "forge" if class.starts_with("net.minecraftforge.") => Some("Forge".to_owned()),
            "neoforge" if class.starts_with("net.neoforged.") => Some("NeoForge".to_owned()),
            "fabric" if class.starts_with("net.fabricmc.loader.") => Some("Fabric Loader".to_owned()),
            "fabric" | "quilt" if class.starts_with("net.fabricmc.fabric.") => {
                let api = mods.by_id("fabric-api").or_else(|| mods.by_id("quilted_fabric_api").filter(|_| loader == "quilt"));
                if api.is_none() && loader == "fabric" && error == "NoClassDefFoundError" { return Some(Finding::new(Cause::FabricApi)); }
                api.as_ref().map(name)
            }
            // One that carries a Java library, or calls a loader that is not here, has no version to match.
            _ if runtime_class(&class) || game_class(&class) => None,
            _ => mods.by_class(&class).or_else(|| mods.by_package(&class)).map(name),
        };
        match other.filter(|other| *other != behind.name) {
            Some(other) => Some(Finding::of_mod(Cause::VersionMismatch, &behind).detail(Some(other))),
            // The mod that made the call did nothing wrong, and the frames name only that one.
            None => (error == "AbstractMethodError").then(|| Finding::of_mod(Cause::ModFailed, &behind)),
        }
    })
}

/// `silentgear.mixins.json`, `mixins.function_api.json` or `create-common.mixins.json`: without the usual words, one name is left.
fn mixin_owner(config: &str) -> Option<&str> {
    const USUAL: [&str; 14] = ["json", "mixins", "mixin", "client", "server", "common", "main", "init", "fabric", "quilt", "forge", "neoforge", "modid", "mixinextras"];
    let mut left = file_name(config).split('.').filter(|part| !USUAL.contains(part));
    let id = left.next().filter(|_| left.next().is_none())?;
    let id = id.rsplit_once(['-', '_']).filter(|(_, part)| USUAL.contains(part)).map_or(id, |(id, _)| id);
    (id.len() > 1 && !platform_id(id)).then_some(id)
}

const MIXIN: [&str; 11] = ["InvalidInjectionException", "InjectionError", "MixinApplyError", "Mixin apply ", "InvalidMixinException",
    "MixinPreProcessorException", "Mixin prepare ", "InvalidAccessorException", "MixinTransformerError", "MixinInitialisationError", "failed injection check"];

fn mixin(text: &str, mods: &Mods) -> Option<Finding> {
    let lines: Vec<&str> = text.lines().filter(|line| has_any(line, &MIXIN)).collect();
    let named = |id: &str| mods.named(Cause::MixinFailed, if is_fabric_api(id) { "fabric-api" } else { id });
    for line in &lines {
        for mark in ["from mod ", "for mod "] {
            let Some(id) = after(line, mark).and_then(|rest| rest.split(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))).next()) else { continue };
            if !id.is_empty() && id != "unknown" { return Some(named(id)); }
        }
    }
    let configs = || lines.iter().filter_map(|line| line.split(|ch: char| ch.is_whitespace() || matches!(ch, '[' | ']' | '(' | ')' | ':')).find(|word| word.ends_with(".json")));
    configs().find_map(|config| mods.by_entry(config)).map(|owner| Finding::of_mod(Cause::MixinFailed, owner))
        // A mod inside another mod's JAR is not in the folder.
        .or_else(|| configs().filter(|config| !mods.has_entry(config)).find_map(mixin_owner).map(named))
}

/// A mod stopped while it parsed text, and its own settings file does not parse.
fn damaged_config(text: &str, id: &str, mods: &Mods, game: &Path) -> Option<Finding> {
    // The ID comes from the log and becomes part of a path.
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) || !has_any(text, &["JsonSyntaxException", "MalformedJsonException", "JsonParseException", "JsonEOFException", "ParsingException", "TomlParseException", "SerializationException"]) {
        return None;
    }
    let mut files = Vec::new();
    for name in [format!("{id}.json"), format!("{id}.toml"), format!("{id}-client.toml"), format!("{id}-common.toml"), format!("{id}/config.json"), format!("{id}/{id}.json")] {
        let Some(bytes) = settings(game, &name) else { continue };
        let bad = if name.ends_with(".json") { serde_json::from_slice::<serde_json::Value>(&bytes).is_err() }
            else { bytes.is_empty() || bytes.contains(&0) };
        if bad { files.push(name); }
    }
    let [name] = &files[..] else { return None };
    Some(Finding::about(Cause::BrokenConfig, file_name(name)).in_file(&format!("config/{name}")).detail(Some(mods.known(id).name)))
}

/// A settings file of a sensible size. Links are not followed.
fn settings(game: &Path, name: &str) -> Option<Vec<u8>> {
    const LIMIT: u64 = 4 << 20;
    let path = safe_join(game, &format!("config/{name}")).ok()?;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= LIMIT).then_some(bytes)
}

/// The heading of what a crash report adds to its stack trace.
const WALKTHROUGH: &str = "\nA detailed walkthrough of the error";

/// Each exception with its own frames, the innermost cause first.
fn chain(text: &str) -> Vec<&str> {
    let text = text.split(WALKTHROUGH).next().unwrap_or(text);
    let mut starts = vec![0];
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("Caused by: ") { starts.push(at); }
        at += line.len();
    }
    starts.push(text.len());
    starts.windows(2).rev().map(|pair| &text[pair[0]..pair[1]]).collect()
}

struct Frame<'a> { class: &'a str, method: &'a str, owner: Option<Owner<'a>> }
enum Owner<'a> { Id(&'a str), File(String) }

impl<'a> Frame<'a> {
    fn of(call: &'a str, owner: Option<Owner<'a>>) -> Self {
        let (class, method) = call.rsplit_once('.').unwrap_or((call, ""));
        Self { class: class.split("$$").next().unwrap_or(class), method, owner }
    }
}

/// `at [loader//][module@version/]package.Class.method(File.java:1) ~[file.jar:?]`
fn frames(text: &str) -> impl Iterator<Item = Frame<'_>> {
    text.lines().filter_map(|line| {
        let line = line.trim_start().strip_prefix("at ")?;
        let (call, rest) = line.split_once('(')?;
        // A lambda's class name has a slash of its own.
        let call = call.split("$$Lambda").next().unwrap_or(call);
        let (module, call) = call.rsplit_once('/').unwrap_or(("", call));
        let owner = module.strip_prefix("TRANSFORMER/").and_then(|name| name.split('@').next()).map(Owner::Id).or_else(|| {
            let jar = rest.split_once("[")?.1;
            let end = jar.find(".jar")? + 4;
            Some(Owner::File(file_name(&percent_decoded(&jar[..end])).to_owned()))
        });
        Some(Frame::of(call, owner))
    })
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = hex { out.push(byte); i += 3; } else { out.push(bytes[i]); i += 1; }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// Java, its libraries and the loaders. They report other people's mistakes.
fn runtime_class(class: &str) -> bool {
    ["java.", "javax.", "jdk.", "sun.", "com.sun.", "org.lwjgl.", "it.unimi.dsi.", "com.google.", "org.apache.", "org.slf4j.", "io.netty.", "org.joml.",
        "org.spongepowered.", "com.llamalad7.", "kotlin.", "kotlinx.", "scala.", "net.fabricmc.", "org.quiltmc.", "cpw.mods.", "net.minecraftforge.", "net.neoforged."]
        .iter().any(|prefix| class.starts_with(prefix))
}

fn game_class(class: &str) -> bool {
    class.starts_with("net.minecraft.") || class.starts_with("com.mojang.") || !class.contains('.')
}

/// Mods other mods build on. A frame of theirs above another mod says nothing.
fn library(owner: &ModFile) -> bool {
    owner.ids.iter().any(|id| matches!(id.as_str(), "fabric-api" | "fabric" | "fabric-language-kotlin" | "kotlinforforge" | "architectury" | "cloth-config" | "cloth_config"
        | "geckolib" | "geckolib3" | "yet_another_config_lib_v3" | "yet-another-config-lib" | "forgeconfigapiport" | "balm" | "puzzleslib" | "collective" | "moonlight"
        | "resourcefullib" | "resourcefulconfig" | "libipn" | "owo" | "cardinal-components" | "midnightlib" | "malilib" | "bookshelf" | "curios" | "trinkets" | "player-animator"
        | "playeranimator" | "connectormod" | "mixinextras" | "completeconfig" | "polymer-core" | "quilted_fabric_api" | "qsl"))
}

/// A mixin's code is merged into the game's class, with the mod's ID in the
/// method name: `handler$bbb000$example-mod$onTick`.
fn handler_id(method: &str) -> Option<&str> {
    let mut parts = method.split('$');
    let (kind, mark, id) = (parts.next()?, parts.next()?, parts.next()?);
    (kind.bytes().all(|b| b.is_ascii_alphabetic()) && mark.len() == 6 && mark.bytes().all(|b| b.is_ascii_alphanumeric()) && mark[3..].bytes().any(|b| b.is_ascii_digit())
        && parts.next().is_some()).then_some(id).filter(|id| !id.starts_with("fabric-") && !platform_id(id))
}

fn owner_of(frame: &Frame, mods: &Mods) -> Option<ModFile> {
    if let Some(id) = handler_id(frame.method) { return Some(mods.known(id)); }
    if runtime_class(frame.class) || game_class(frame.class) { return None; }
    match &frame.owner {
        Some(Owner::Id(id)) if !platform_id(id) => Some(mods.known(id)),
        Some(Owner::File(file)) => mods.by_file(file).cloned(),
        _ => None,
    }.or_else(|| mods.by_class(frame.class).cloned())
}

/// The mod closest to where the exception came from. Sure only when no
/// Minecraft code lies in between; far away it is a mod that merely ran.
fn blame<'a>(frames: impl Iterator<Item = Frame<'a>>, mods: &Mods) -> Option<(ModFile, bool)> {
    let mut between = 0;
    let mut fallback = None;
    for frame in frames.take(400) {
        match owner_of(&frame, mods) {
            Some(owner) if library(&owner) => { fallback.get_or_insert((owner, between)); }
            Some(owner) => return Some((owner, between == 0)),
            None if game_class(frame.class) => {
                between += 1;
                if between > 3 { break; }
            }
            None => {}
        }
    }
    fallback.filter(|(_, between)| *between == 0).map(|(owner, _)| (owner, false))
}

#[cfg(test)]
#[path = "crash_findings_tests.rs"]
mod tests;
