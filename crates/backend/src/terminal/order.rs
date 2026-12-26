//! Keeps the folders of the project's tools first on PATH in a new shell. The user's own settings run when the shell starts and often
//! put other folders in front, so bash, zsh and fish get a few lines of ours that run after those settings. They leave nothing else
//! behind: no prompt, hook, alias or history. Any other shell starts as it always did.

use super::text;
use protocol::ToolCommand;
use rustix::process::getuid;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::DirBuilder;
use std::io::{self, Error};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{self, Path, PathBuf};
use std::{env, fs, process, thread};

/// Names the folders for the lines below, which remove it again. fish splits a variable at each `:` if its name ends in PATH.
const FIRST: &str = "SUPEREDIT_FIRST_PATH";

/// Where zsh finds the user's settings, while `ZDOTDIR` leads it to ours.
const USERS_ZDOTDIR: &str = "SUPEREDIT_ZDOTDIR";

/// bash reads this in place of `~/.bashrc`. The function is read before the user's settings, so their aliases cannot change it.
/// Its variables have names that nobody else uses: the settings can forbid any change to a name, also inside a function.
const BASH: &str = r#"# superedit starts bash with this file. It reads your own settings as bash does, and then puts the tools of the
# open project first on PATH again.
__superedit_path() {
  local superedit_old=${PATH-}: superedit_new= superedit_one superedit_first
  while [ -n "$superedit_old" ]; do
    superedit_one=${superedit_old%%:*} superedit_old=${superedit_old#*:} superedit_first=$SUPEREDIT_FIRST_PATH:
    while [ -n "$superedit_first" ] && [ "$superedit_one" != "${superedit_first%%:*}" ]; do
      superedit_first=${superedit_first#*:}
    done
    [ -n "$superedit_first" ] || superedit_new=$superedit_new:$superedit_one
  done
  PATH=$SUPEREDIT_FIRST_PATH$superedit_new
  unset SUPEREDIT_FIRST_PATH
  unset -f __superedit_path
}
"#;
/// bash has read the file of the system by now, if it was built with one.
const BASH_SETTINGS: &str = "if [ -e ~/.bashrc ]; then . ~/.bashrc; fi\n";

/// What a login shell reads. bash reads no file of ours if it is one, so it is started as a plain shell that reads the same files.
const BASH_LOGIN_SETTINGS: &str = "if [ -e /etc/profile ]; then . /etc/profile; fi
if [ -e ~/.bash_profile ]; then . ~/.bash_profile
elif [ -e ~/.bash_login ]; then . ~/.bash_login
elif [ -e ~/.profile ]; then . ~/.profile
fi
";

/// zsh reads this in place of the user's `.zshenv`, and all later files where it always did. `sched` runs its command once, just
/// before the first prompt. The user's settings cannot empty its list as they can empty the list of prompt functions.
const ZSH: &str = r#"# superedit starts zsh with this file. It gives ZDOTDIR back and reads your own .zshenv, and zsh reads the rest of
# your settings itself. Before the first prompt, the tools of the open project are put first on PATH again.
if (( ${+SUPEREDIT_ZDOTDIR} )); then
  ZDOTDIR=$SUPEREDIT_ZDOTDIR
  unset SUPEREDIT_ZDOTDIR
else
  unset ZDOTDIR
fi
__superedit_path() {
  emulate -L zsh
  local -a superedit_first
  superedit_first=("${(@s.:.)SUPEREDIT_FIRST_PATH}")
  path=("${(@)superedit_first}" "${(@)path:|superedit_first}")
  unset SUPEREDIT_FIRST_PATH
  unfunction __superedit_path
}
sched +0 __superedit_path
if [[ -e ${ZDOTDIR-$HOME}/.zshenv ]]; then
  source ${ZDOTDIR-$HOME}/.zshenv
fi
"#;

/// fish runs this after the user's settings.
const FISH: &str = "begin; set -l rest; for one in $PATH; contains -- $one $SUPEREDIT_FIRST_PATH; or set -a rest $one; end; \
                    set -gx PATH $SUPEREDIT_FIRST_PATH $rest; set -e SUPEREDIT_FIRST_PATH; end";

/// Changes how a shell is started, so that the folders in `first` are at the start of PATH again once the user's settings have run,
/// each of them once. `first` is joined like PATH. On an error nothing is changed.
pub fn keep_first(
    shell: &mut ToolCommand,
    changes: &mut HashMap<String, Option<String>>,
    first: String,
) -> io::Result<()> {
    match shell.program.rsplit('/').next() {
        Some("bash") => {
            let is_login = shell.args.iter().any(|arg| arg == "-l");
            let (name, settings) =
                if is_login { ("bash_profile", BASH_LOGIN_SETTINGS) } else { ("bashrc", BASH_SETTINGS) };
            let file = write(&own_folder()?, name, &format!("{BASH}{settings}__superedit_path\n"))?;
            shell.args = vec!["--rcfile".into(), file];
        }
        Some("zsh") => {
            let users = env::var_os("ZDOTDIR").map(OsString::into_string).transpose();
            let users = users.map_err(|_| Error::other("ZDOTDIR is not UTF-8"))?;
            let folder = own_folder()?;
            write(&folder, ".zshenv", ZSH)?;
            changes.insert("ZDOTDIR".into(), Some(text(&folder)?));
            changes.insert(USERS_ZDOTDIR.into(), users);
        }
        Some("fish") => shell.args.extend(["-C".into(), FISH.into()]),
        _ => return Ok(()),
    }
    changes.insert(FIRST.into(), Some(first));
    Ok(())
}

/// Makes the folder for our files, which only this user may change. In any other, another user could put commands for the shell.
fn own_folder() -> io::Result<PathBuf> {
    let user = getuid().as_raw();
    let shared = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, PathBuf::from);
    let folder = path::absolute(shared)?.join(format!("superedit-{user}"));
    // It is there after the first terminal. Whatever is there is looked at next, and a link counts as itself.
    let _ = DirBuilder::new().mode(0o700).create(&folder);
    let found = fs::symlink_metadata(&folder)?;
    if found.uid() != user || found.mode() & 0o077 != 0 {
        return Err(Error::other("the folder for the shell's settings is not ours alone"));
    }
    Ok(folder)
}

/// Returns the path of the file. A shell that starts at this moment reads the old file or the new one, never a half.
fn write(folder: &Path, name: &str, content: &str) -> io::Result<String> {
    let new = folder.join(format!("{name}.{}.{:?}", process::id(), thread::current().id()));
    fs::write(&new, content)?;
    let file = folder.join(name);
    fs::rename(new, &file)?;
    text(&file)
}
