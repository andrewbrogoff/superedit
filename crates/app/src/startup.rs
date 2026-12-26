//! What must be known before the window opens: the folder to work on, and where to keep what must survive a crash.
//! On Linux, also a setting for the window's memory.

use std::fs::DirBuilder;
use std::path::{Path, PathBuf, absolute};
use std::{env, io};
use ui::running::{self, OpenFile};

/// Turns the folder from the command line into an absolute path, or says why it cannot be opened.
pub fn folder_to_open(argument: &Path) -> Result<PathBuf, String> {
    let explain = |error| format!("{} cannot be opened: {error}", argument.display());
    let folder = absolute(argument).map_err(explain)?;
    if !folder.metadata().map_err(explain)?.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    Ok(folder)
}

/// Resolves an explicit argument in the caller's working directory. A running window may take it instead.
pub fn window_to_open(argument: &Path, state_dir: PathBuf) -> Result<Option<ui::Options>, String> {
    let explain = |error: std::io::Error| format!("{} cannot be opened: {error}", argument.display());
    let name = argument.to_str().ok_or_else(|| format!("{} is not a Unicode name", argument.display()))?;
    let (name, point) = protocol::file_place(name, |name| Path::new(name).exists());
    let path = absolute(name).map_err(explain)?;
    let (folder, mut file) = if path.is_dir() {
        if point.is_some() {
            return Err(format!("{} is a folder. Give a file to open at that line.", path.display()));
        }
        (Some(ui::real_folder(&path)), None)
    } else {
        let path = file_path(&path).map_err(explain)?;
        (None, Some(OpenFile { path, point }))
    };
    if running::send(&state_dir, folder.as_deref(), file.as_ref()).map_err(explain)? {
        return Ok(None);
    }
    // Only a new window needs a real parent. An existing one may know the file through a directory link.
    let folder = if let Some(file) = &mut file {
        let name = Path::new(&file.path);
        file.path = for_new_window(name).map_err(explain)?;
        Some(ui::folder_for_file(&state_dir, Path::new(&file.path)))
    } else {
        folder
    };
    Ok(Some(ui::Options { folder, file, state_dir, smoke: false }))
}

/// Check an existing file or the parent of a new one without losing the path the user typed.
fn file_path(path: &Path) -> io::Result<String> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    protocol::tree_path(parent, path)?;
    match path.symlink_metadata() {
        Ok(_) if path.metadata()?.is_file() => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound && parent.is_dir() => {}
        Err(error) => return Err(error),
        _ => return Err(io::Error::other("choose a regular file")),
    }
    unicode(ui::disk_spelling(path))
}

fn for_new_window(path: &Path) -> io::Result<String> {
    let parent = path.parent().unwrap();
    if path.is_symlink() {
        let target = path.canonicalize()?;
        if !target.starts_with(parent.canonicalize()?) {
            return unicode(ui::disk_spelling(&target));
        }
    }
    unicode(ui::real_folder(parent).join(path.file_name().unwrap()))
}

fn unicode(path: PathBuf) -> io::Result<String> {
    path.into_os_string().into_string().map_err(|_| io::Error::other("the name is not Unicode"))
}

/// Finds the folder for what must survive a crash, above all unsaved text, and creates it if needed. A new one can be read only by this user.
pub fn state_folder() -> Result<PathBuf, String> {
    // A relative path would lead into whatever folder we were started in, perhaps the user's project.
    private_state(usual_place())
}

pub(crate) fn private_state(place: Option<PathBuf>) -> Result<PathBuf, String> {
    let place = place.filter(|place| place.is_absolute());
    let folder = place.ok_or("there is no home folder to keep unsaved text in")?.join("superedit");
    let mut builder = DirBuilder::new();
    // On Windows, the user's own folders are private already, and so is everything in them.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let created = builder.recursive(true).create(&folder);
    created.map_err(|error| format!("{} cannot be created: {error}", folder.display()))?;
    Ok(folder)
}

/// A setting of the C library, which it reads only when a program starts.
///
/// The library hands out memory from separate areas, and a large tree of code goes back to the system only if nothing else was put behind it
/// in its area. By default there are as many areas as processors (seen in version 2.44), so the threads share them. Some reading thread
/// then gets the window's, and 100 MB stay behind. With more areas than threads, each has its own.
#[cfg(target_os = "linux")]
pub(crate) const MEMORY_SETTING: (&str, &str) = ("GLIBC_TUNABLES", "glibc.malloc.arena_max=256");

/// Starts this program again in the same process, with [`MEMORY_SETTING`]. Does nothing if there is one already, perhaps the user's own.
/// Each area also reserves addresses, 64 MB at a time. So a user who limits either those or the areas gets no restart, because the window
/// might not open under such a limit.
#[cfg(target_os = "linux")]
pub fn restart_with_memory_setting() {
    use rustix::process::{Resource, getrlimit};
    use std::ffi::{CString, OsString};
    use std::os::unix::ffi::OsStringExt;
    let (name, value) = MEMORY_SETTING;
    let is_limited = getrlimit(Resource::As).current.is_some() || env::var_os("MALLOC_ARENA_MAX").is_some();
    if env::var_os(name).is_none()
        && !is_limited
        && let Ok(program) = env::current_exe()
    {
        let text = |text: OsString| CString::new(text.into_vec()).expect("the system's texts end with their only zero");
        let arguments: Vec<_> = env::args_os().map(text).collect();
        let variables = env::vars_os().chain([(name.into(), value.into())]);
        let variables: Vec<_> = variables.map(|(name, value)| text([name, value].join("=".as_ref()))).collect();
        // This only comes back if it fails. Then the window works too, but may need more memory. The `exec` of the standard library would
        // leave a changed signal behind, with which the window ends when it writes to a backend that has just died.
        let _ = nix::unistd::execve(&text(program.into()), &arguments, &variables);
    }
}

/// Where programs keep such things on this system.
fn usual_place() -> Option<PathBuf> {
    if cfg!(windows) {
        return env::var_os("LOCALAPPDATA").map(PathBuf::from);
    }
    if cfg!(target_os = "macos") {
        return Some(env::home_dir()?.join("Library/Application Support"));
    }
    let chosen = env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|place| place.is_absolute());
    chosen.or_else(|| Some(env::home_dir()?.join(".local/state")))
}
