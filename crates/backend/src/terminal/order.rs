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

/// The variables that name a Python environment, and ours that bring their values through the settings, which may have chosen another
/// one. They must name the one whose Python is found first, because `uv pip install` writes into it. uv looks at `VIRTUAL_ENV` first,
/// so a project with conda must have none.
const ENVIRONMENTS: [(&str, &str); 2] =
    [("VIRTUAL_ENV", "SUPEREDIT_VIRTUAL_ENV"), ("CONDA_PREFIX", "SUPEREDIT_CONDA_PREFIX")];

/// Where zsh finds the user's settings, while `ZDOTDIR` leads it to ours.
const USERS_ZDOTDIR: &str = "SUPEREDIT_ZDOTDIR";

/// bash reads this in place of `~/.bashrc`. The function is read before the user's settings, so their aliases cannot change it.
/// Its variables have names that nobody else uses: the settings can forbid any change to a name, also inside a function.
/// The inner loop leaves `superedit_first` non-empty exactly when the folder is one of ours. It compares with `[`, because `case`
/// takes large and small letters as the same after `shopt -s nocasematch` in the settings.
/// The settings can forbid a change to a variable. Then none is changed, so that they still fit together. The line in `( )` finds that out,
/// with `unset`, because bash 3.2 on a Mac would not leave the `( )` after an assignment that is forbidden.
const BASH: &str = r#"# superedit starts bash with this file. It reads your own settings as bash does, and then puts the tools of the
# open project first on PATH again.
__superedit_path() {
  local superedit_old=${PATH-}: superedit_new=$SUPEREDIT_FIRST_PATH superedit_one superedit_first
  local superedit_venv=${SUPEREDIT_VIRTUAL_ENV-} superedit_conda=${SUPEREDIT_CONDA_PREFIX-}
  while [ -n "$superedit_old" ]; do
    superedit_one=${superedit_old%%:*} superedit_old=${superedit_old#*:} superedit_first=$SUPEREDIT_FIRST_PATH:
    while [ -n "$superedit_first" ] && [ "$superedit_one" != "${superedit_first%%:*}" ]; do
      superedit_first=${superedit_first#*:}
    done
    [ -n "$superedit_first" ] || superedit_new=$superedit_new:$superedit_one
  done
  unset SUPEREDIT_FIRST_PATH SUPEREDIT_VIRTUAL_ENV SUPEREDIT_CONDA_PREFIX
  unset -f __superedit_path
  (unset PATH VIRTUAL_ENV CONDA_PREFIX) 2> /dev/null || return 0
  PATH=$superedit_new
  if [ -n "$superedit_venv" ]; then
    export VIRTUAL_ENV=$superedit_venv
  elif [ -n "$superedit_conda" ]; then
    unset VIRTUAL_ENV
    export CONDA_PREFIX=$superedit_conda
  fi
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
/// zsh guards `PATH` and `path` apart, though they are one list. What the settings forbid for one is not done through the other.
/// `BASH` says why one forbidden change stops all.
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
  local superedit_venv=${SUPEREDIT_VIRTUAL_ENV-} superedit_conda=${SUPEREDIT_CONDA_PREFIX-}
  local -a superedit_first
  superedit_first=("${(@s.:.)SUPEREDIT_FIRST_PATH}")
  unset SUPEREDIT_FIRST_PATH SUPEREDIT_VIRTUAL_ENV SUPEREDIT_CONDA_PREFIX
  unfunction __superedit_path
  [[ ${(t)PATH}${(t)path}${(t)VIRTUAL_ENV}${(t)CONDA_PREFIX} == *readonly* ]] && return
  path=("${(@)superedit_first}" "${(@)path:|superedit_first}")
  if [[ -n $superedit_venv ]]; then
    export VIRTUAL_ENV=$superedit_venv
  elif [[ -n $superedit_conda ]]; then
    unset VIRTUAL_ENV
    export CONDA_PREFIX=$superedit_conda
  fi
}
sched +0 __superedit_path
if [[ -e ${ZDOTDIR-$HOME}/.zshenv ]]; then
  source ${ZDOTDIR-$HOME}/.zshenv
fi
"#;

/// fish runs this after the user's settings. The last command removes a name that is always there: removing one that is missing fails, and
/// the first prompt would show that. A variable with `-U` is kept for all shells. It is hidden here and not removed.
const FISH: &str = "begin; set -l rest; for one in $PATH; contains -- $one $SUPEREDIT_FIRST_PATH; or set -a rest $one; end; \
                    if test -n \"$SUPEREDIT_VIRTUAL_ENV\"; set -gx VIRTUAL_ENV $SUPEREDIT_VIRTUAL_ENV; \
                    else if test -n \"$SUPEREDIT_CONDA_PREFIX\"; set -gx CONDA_PREFIX $SUPEREDIT_CONDA_PREFIX; \
                    set -eg VIRTUAL_ENV; set -qUx VIRTUAL_ENV; and set -gx VIRTUAL_ENV ''; end; \
                    set -e SUPEREDIT_VIRTUAL_ENV; set -e SUPEREDIT_CONDA_PREFIX; \
                    set -gx PATH $SUPEREDIT_FIRST_PATH $rest; set -e SUPEREDIT_FIRST_PATH; end";

/// Changes how a shell is started, so that the folders in `first` are at the start of PATH again once the user's settings have run,
/// each of them once, and the project's Python environment is again the one that `changes` names. `first` is joined like PATH. On an error
/// nothing is changed.
///
/// zsh reads the files in `before_ours` before ours. If one of them uses `ZDOTDIR`, it may choose the folder of the user's settings
/// from what it finds there. Our folder there would hide all those settings, so zsh then starts as it always did.
pub fn keep_first(
    shell: &mut ToolCommand,
    changes: &mut HashMap<String, Option<String>>,
    first: String,
    before_ours: &[&str],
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
            // Only skip whole-line comments. A later `#` can be quoted or part of an expansion such as `${#PATH}`.
            let names_it =
                |line: &str| !line.trim_start_matches([' ', '\t']).starts_with('#') && line.contains("ZDOTDIR");
            if before_ours
                .iter()
                .any(|file| fs::read(file).is_ok_and(|text| String::from_utf8_lossy(&text).lines().any(names_it)))
            {
                return Ok(());
            }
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
    for (name, ours) in ENVIRONMENTS {
        changes.extend(changes.get(name).cloned().map(|place| (ours.into(), place)));
    }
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
