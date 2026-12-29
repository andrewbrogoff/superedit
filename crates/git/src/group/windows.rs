//! A Windows job can report zero active processes before the last child has closed its files.
//! Hold wait handles across termination, even when the program that started the children has already exited.

use super::{Group, LAST_WORDS, wait_until};
use process_wrap::std::{CommandWrap, JobObject};
use std::io;
use std::os::windows::io::AsRawHandle;
use win32job::Job;
use winsafe::{HPROCESS, co, guard::CloseHandleGuard};

pub(super) fn start(command: &mut CommandWrap) -> io::Result<Group> {
    // process-wrap starts the child suspended and resumes it in its own job. Its safe API cannot list
    // the members, so add a job around that one before the child can start any programs.
    let job = Job::create()?;
    command.wrap(JobObject);
    let child = command.spawn_with(|command| {
        let mut child = command.spawn()?;
        if let Err(error) = job.assign_process(child.as_raw_handle() as isize) {
            if child.kill().is_ok() {
                let _ = child.wait();
            }
            return Err(error.into());
        }
        Ok(child)
    })?;
    Ok(Group(child, job))
}

// A child can exit during the snapshot, or start another one after it. Only the job is used to kill.
// If Windows cannot list the members, the ordinary job wait still applies.
pub(super) fn members(job: &Job) -> Vec<CloseHandleGuard<HPROCESS>> {
    job.query_process_id_list()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|number| HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, number.try_into().ok()?).ok())
        .collect()
}

pub(super) fn wait_for_exit(group: &mut Group, members: &[CloseHandleGuard<HPROCESS>]) {
    wait_until(LAST_WORDS, || {
        !matches!(group.0.try_wait(), Ok(None))
            && members.iter().all(|member| member.WaitForSingleObject(Some(0)) != Ok(co::WAIT::TIMEOUT))
    });
}
