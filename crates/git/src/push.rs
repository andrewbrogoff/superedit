//! Pushing: the commits of one branch go to one place, and never by force.
//!
//! Git can send much more with a push, and to many places, as the user's settings say. Here only the branch goes, and only to the place where
//! Git itself would send it, or to the one that the user has agreed to. If the settings want something else, the user does it in a terminal.

use crate::commit::run;
use crate::records::{LOCAL, Settings};
use crate::remote::{NOT_BEGUN, not_done, without_logins};
use crate::{Repo, failed, not_started};
use protocol::{Event, Failure, Outcome, PushTo, Response};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

struct Target {
    /// Its name, or its address.
    remote: String,
    /// The full name of the branch there.
    there: String,
    is_new: bool,
}

impl Repo {
    pub(crate) fn push(
        &self,
        branch: &str,
        agreed: Option<&PushTo>,
        stop: &AtomicBool,
        tell: &dyn Fn(Event),
    ) -> Result<Response, Failure> {
        let (before, listing) = (self.head_on(branch)?, self.list_settings()?);
        if before.1 == self.empty_folder()? {
            return Err(failed("There is no commit yet, so there is nothing to push."));
        }
        let settings = Settings::read(&listing);
        let Target { remote, there, is_new } = self.target(branch, &settings)?;
        let name = there.strip_prefix(LOCAL).unwrap_or(&there).to_owned();
        let to = PushTo { remote: without_logins(&remote), branch: name };
        // The settings can have changed since the question. Nothing ever goes to another place than the one in the question.
        if agreed.map_or(is_new, |agreed| *agreed != to) {
            return Ok(Response::Remote {
                outcome: Outcome::AskFirst { to, will_follow: is_new },
                said: String::new(),
            });
        }
        if stop.load(Relaxed) {
            return Ok(NOT_BEGUN);
        }
        let mut command = self.over_network();
        // In this format, Git's words for what became of the branch are the same in every language. And only the branch goes: a tag that is
        // public cannot be taken back, and with some settings Git would push submodules instead of it.
        command.args(["push", "--porcelain", "--no-follow-tags", "--no-recurse-submodules"]);
        if is_new {
            command.arg("--set-upstream");
        }
        // Both names are written out. So none is an option or a tag, and no `+` forces anything.
        command.args(["--", &remote, &format!("{LOCAL}{branch}:{there}")]);
        let end = run(command, "", stop, tell).map_err(not_started)?;
        let has = |words: &str| end.said.contains(words);
        let is_behind = has("[rejected] (fetch first)") || has("[rejected] (non-fast-forward)");
        let outcome = match end.status.success() {
            true if has("\t[up to date]") => Outcome::NothingNew,
            true => Outcome::Pushed(to),
            // A pull helps only if it asks the same place.
            false if is_behind && settings.followed(branch) == Some((&*remote, &*there)) => Outcome::PullFirst,
            false => return Ok(not_done(&end, end.was_stopped)),
        };
        // Such as the address for a new pull request. The rest only says what the window says too.
        let said: Vec<_> = end.said.lines().filter(|line| line.starts_with("remote:")).collect();
        Ok(Response::Remote { outcome, said: without_logins(&said.join("\n")) })
    }

    /// Where a push of this branch goes. R is the remote for it, as Git chooses it: `branch.NAME.pushRemote`, or else `remote.pushDefault`, or
    /// else `branch.NAME.remote`, or else the only remote or `origin`.
    ///
    /// | This branch follows            | `push.default`  | goes to              | is new, so the user is asked |
    /// |--------------------------------|-----------------|----------------------|------------------------------|
    /// | nothing                        | any             | its own name on R    | yes                          |
    /// | its own name on R              | any             | its own name on R    | no                           |
    /// | another name on R              | `upstream`      | that one             | no                           |
    /// | another name on R              | any other       | its own name on R    | yes                          |
    /// | a branch somewhere else than R | not `upstream`  | its own name on R    | no: this was set up          |
    ///
    /// Nowhere if R is this repository, or if the user has told Git something else: `push.default=nothing`, `upstream` in the last row,
    /// several branches to follow on R, `remote.R.push`, `remote.R.mirror` or several addresses of R.
    fn target(&self, branch: &str, settings: &Settings) -> Result<Target, Failure> {
        let followed = settings.followed(branch);
        let set_up = settings.get(&format!("branch.{branch}.pushremote")).or(settings.get("remote.pushdefault"));
        let remote = match set_up.or(settings.remote(branch)) {
            Some(remote) => remote.to_owned(),
            None => self.usual_remote()?,
        };
        let refuse = |why: &str| Err(failed(format!("{why} Push it in a terminal, and name the place.")));
        if remote == "." {
            return refuse(&format!("Your Git settings keep {branch} in this repository, and not on a server."));
        }
        let (default, own) = (settings.get("push.default"), format!("{LOCAL}{branch}"));
        let wants_upstream = matches!(default, Some("upstream" | "tracking"));
        let is_elsewhere = followed.is_some_and(|(its_remote, _)| its_remote != remote);
        let mirror = format!("remote.{remote}.mirror");
        // Git knows many words for yes and no.
        let is_mirror = settings.get(&mirror).is_some()
            && self.git(&["config", "--type=bool", "--get", &mirror], b"")? == b"true\n";
        let (merge, push) = (format!("branch.{branch}.merge"), format!("remote.{remote}.push"));
        let [push_address, address] = ["pushurl", "url"].map(|name| format!("remote.{remote}.{name}"));
        let address = if settings.get(&push_address).is_some() { push_address } else { address };
        let says_otherwise = [
            (default == Some("nothing"), "push.default=nothing".into()),
            (wants_upstream && is_elsewhere, "push.default=upstream, and another remote to push to".into()),
            (!is_elsewhere && settings.all(&merge).count() > 1, format!("more than one {merge}")),
            (settings.get(&push).is_some(), push),
            (is_mirror, mirror),
            // Git would push to each of them, and the question names one place.
            (settings.all(&address).count() > 1, format!("more than one {address}")),
        ];
        if let Some((_, setting)) = says_otherwise.iter().find(|(is_set, _)| *is_set) {
            let setting = without_logins(setting);
            return refuse(&format!(
                "Your Git settings have {setting}, so a push can mean something else than this branch."
            ));
        }
        Ok(match followed.filter(|_| !is_elsewhere) {
            Some((_, there)) if there == own || wants_upstream => Target { remote, there: there.into(), is_new: false },
            _ => Target { remote, there: own, is_new: !is_elsewhere },
        })
    }
}
