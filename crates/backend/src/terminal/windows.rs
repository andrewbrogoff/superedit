//! One host owns the pseudo console. The backend alone holds its job open, so even a stuck console
//! and all its programs go away together on Stop or if the backend dies.

mod control;
mod flow;
mod launch;

pub use alacritty_terminal::event::WindowSize;
pub use control::{Control, Terminals};
pub use flow::{Flow, MOST_IN_PIECE};
pub use launch::Launch;

use alacritty_terminal::event::OnResize;
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite};
use flume::{Receiver, Selector};
use polling::{Event, Events, PollMode, Poller};
use protocol::ToolCommand;
use protocol::frame::{read_frame, write_frame};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::{self, Error, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitCode, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{env, thread};
use win32job::{ExtendedLimitInfo, Job};
use winsafe::{GetSystemDirectory, HPROCESS, co};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const STILL_ACTIVE: u32 = 259;
const GRACE: Duration = Duration::from_secs(1);

/// Windows PowerShell ships with the system. Neither PATH nor the project chooses the executable.
pub fn shell() -> io::Result<ToolCommand> {
    let system = GetSystemDirectory().map_err(Error::other)?;
    Ok(ToolCommand { program: format!(r"{system}\WindowsPowerShell\v1.0\powershell.exe"), args: vec![] })
}

#[derive(Serialize, Deserialize)]
struct Start {
    folder: PathBuf,
    program: String,
    args: Vec<String>,
    changes: HashMap<String, String>,
    size: [u16; 2],
}

fn dimensions(size: WindowSize) -> io::Result<[u16; 2]> {
    let cells = [size.num_cols, size.num_lines];
    if !cells.iter().all(|&n| (1..=i16::MAX as u16).contains(&n)) {
        return Err(Error::other("the terminal size is out of range"));
    }
    Ok(cells)
}

fn window([num_cols, num_lines]: [u16; 2]) -> WindowSize {
    // ConPTY uses only the cell counts.
    WindowSize { num_cols, num_lines, cell_width: 0, cell_height: 0 }
}

#[derive(Serialize, Deserialize)]
enum Request {
    Read(usize),
    Write(Vec<u8>),
    Resize([u16; 2]),
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Output(Vec<u8>),
    Written(usize),
    Exit(u32),
}

// Windows can spell the same drive as a UNC path or use a short file name. Look for
// redirections in the approved path itself, including junctions in its parents.
fn check_place(root: &Path) -> io::Result<()> {
    if root.is_absolute() && root.ancestors().all(|p| p.symlink_metadata().is_ok_and(|m| m.is_dir())) {
        return Ok(());
    }
    if root.is_dir()
        && let Ok(real) = root.canonicalize()
    {
        let path = real.to_string_lossy().replacen(r"\\?\UNC\", r"\\", 1);
        let path = path.trim_start_matches(r"\\?\");
        return Err(Error::other(format!("the folder is reached through a link. Open {path} instead")));
    }
    Err(Error::other("the open folder was moved or replaced. Open it again"))
}

/// Assign the waiting host before the final check of trust. Only the private pipe can release it.
pub fn start(
    root: &Path,
    folder: &Path,
    launch: Launch,
    changes: HashMap<String, Option<String>>,
    size: WindowSize,
    register: impl FnOnce(u32) -> io::Result<()>,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Terminal> {
    let size = dimensions(size)?;
    let (command, shell) = match launch {
        Launch::Shell(command) => (command, true),
        Launch::Program(command) => (command, false),
    };
    let ToolCommand { program, args } = command;
    if !Path::new(&program).is_absolute() || program.contains(['"', '\0']) {
        return Err(Error::other("the terminal needs the full path to the program"));
    }
    if args.iter().any(|arg| arg.contains('\0')) {
        return Err(Error::other("a terminal argument contains a null character"));
    }
    // CreateProcessW also needs room for the trailing separator and the terminating null.
    if folder.as_os_str().encode_wide().count() > 258 {
        return Err(Error::other("the folder path is too long for Windows shells"));
    }
    // Without FILE_SHARE_DELETE neither directory can be replaced until CreateProcessW has returned.
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let mut hold = OpenOptions::new();
    hold.read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    // Pin before checking so the approved folder cannot be swapped for a junction in between.
    let opened = hold.open(root);
    check_place(root)?;
    let _root = opened?;
    // A handle on the target would not stop a junction in the launch path being redirected.
    let _working;
    if folder != root {
        _working = hold.open(folder)?;
        check_place(folder)?;
        if !folder.canonicalize()?.starts_with(root.canonicalize()?) {
            return Err(Error::other("the terminal folder is outside the project"));
        }
    }

    let executable = env::current_exe()?;
    let mut host = Command::new(&executable);
    host.arg("--terminal-host")
        .current_dir(executable.parent().unwrap())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());

    // Alacritty can add variables but cannot remove them. Never give the host a project's DLL search path.
    let mut variables = HashMap::new();
    let mut names = HashSet::new();
    for (name, value) in changes {
        if name.is_empty() || name.contains(['=', '\0']) || value.as_ref().is_some_and(|v| v.contains('\0')) {
            return Err(Error::other("invalid terminal environment"));
        }
        let key = name.to_uppercase();
        if matches!(key.as_str(), "TERM" | "COLORTERM") {
            continue;
        }
        if !names.insert(key) {
            return Err(Error::other("the terminal environment sets a variable twice"));
        }
        if let Some(value) = value {
            variables.insert(name, value);
        } else {
            host.env_remove(name);
        }
    }
    variables.insert("TERM".into(), "xterm-256color".into());
    variables.insert("COLORTERM".into(), "truecolor".into());
    let start = Start { folder: folder.into(), program, args, changes: variables, size };

    let job = Job::create_with_limit_info(ExtendedLimitInfo::new().limit_kill_on_job_close())?;
    let child = host.spawn()?;
    job.assign_process(child.as_raw_handle() as isize)?;
    register(child.id())?;
    connect(job, child, start, shell, cancelled)
}

fn connect(
    job: Job,
    mut child: std::process::Child,
    start: Start,
    shell: bool,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Terminal> {
    let mut pipe = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let (send, replies) = flume::bounded(3);
    let (ready, started) = mpsc::channel();
    if cancelled() {
        return Err(Error::other("the terminal start was cancelled"));
    }
    // Even writing the request can block when a host is slow to load.
    thread::spawn(move || {
        let result = write_frame(&mut pipe, &start).and_then(|()| read_frame::<Result<u32, String>>(&mut output));
        if ready.send((pipe, result)).is_err() {
            return;
        }
        while let Ok(Some(reply)) = read_frame(&mut output) {
            if send.send(reply).is_err() {
                break;
            }
        }
    });
    let end = Instant::now() + Duration::from_secs(10);
    let (pipe, result) = loop {
        let reply = started.recv_timeout(Duration::from_millis(10));
        if cancelled() {
            return Err(Error::other("the terminal start was cancelled"));
        }
        match reply {
            Ok(started) => break started,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < end => (),
            Err(_) => return Err(Error::other("the terminal host did not start")),
        }
    };
    let leader = result?.ok_or_else(|| Error::other("lost the terminal host"))?.map_err(Error::other)?;
    Ok(Terminal {
        job: Some(job),
        host: child.id(),
        leader,
        leader_start: creation(leader),
        pipe: Some(pipe),
        resize: None,
        exited: false,
        replies,
        prompt: (!shell).then(HashMap::new),
        reading: false,
        drained: false,
        writing: false,
        pending: VecDeque::new(),
    })
}

/// The worker's end of the private pipes. At most one read and one write are outstanding.
pub struct Terminal {
    job: Option<Job>,
    host: u32,
    leader: u32,
    leader_start: Option<u64>,
    pipe: Option<ChildStdin>,
    resize: Option<[u16; 2]>,
    exited: bool,
    replies: Receiver<Reply>,
    prompt: Option<HashMap<u32, u64>>,
    reading: bool,
    drained: bool,
    writing: bool,
    pending: VecDeque<u8>,
}

/// Progress since the last wakeup.
#[derive(Default)]
pub struct Activity {
    /// A control notification arrived or its sender closed.
    pub control: bool,
    /// Bytes accepted by the pseudo console.
    pub written: usize,
    /// Output bytes, with zero marking the end after the quiet period.
    pub read: Option<usize>,
    /// Reported once, possibly before the last output.
    pub exit: Option<ExitStatus>,
}

impl Control {
    fn finish(&mut self, mut terminal: Terminal, exit: io::Result<ExitStatus>) -> (Option<i32>, String) {
        let code = exit.as_ref().ok().and_then(|status| status.code());
        let mut result = exit.map(drop);
        let mut reasons = Vec::new();
        let mut deadline = Some(Instant::now() + GRACE);
        let mut left = None;
        while result.is_ok() && !terminal.is_drained() {
            let wait = deadline.map(|end| end.saturating_duration_since(Instant::now()));
            if wait == Some(Duration::ZERO) {
                // End the writers, keeping the host and console alive for the last output.
                deadline = None;
                match terminal.end_writers() {
                    Ok(names) if !names.is_empty() => {
                        reasons.push(format!("Ended {} after the shell exited", names.join(", ")))
                    }
                    Ok(_) => (),
                    Err(error) => {
                        // A program we cannot stop might print forever. Count bytes, not time waiting for the window.
                        reasons.push(error.to_string());
                        left = Some(1usize << 20);
                    }
                }
                continue;
            }
            result = self.step(&mut terminal, wait).map(|activity| {
                if let Some(bytes) = &mut left {
                    *bytes = bytes.saturating_sub(activity.read.unwrap_or(0));
                }
            });
            if left == Some(0) {
                reasons.push(
                    "A program that goes on without the shell printed more than 1 MiB. The rest was left out".into(),
                );
                break;
            }
        }
        terminal.stop();
        if let Err(error) = result {
            reasons.push(error.to_string());
        }
        (code, reasons.join(". "))
    }
}

impl Terminal {
    /// The shell or program's own process number.
    pub fn leader(&self) -> u32 {
        self.leader
    }

    /// On normal exit the worker drains the host first. Stop abandons any remaining output.
    pub fn stop(&mut self) {
        // EOF ends the host. Windows then gives console programs a chance to save on hangup.
        self.pipe.take();
        let end = Instant::now() + GRACE;
        while Instant::now() < end && self.members().is_ok_and(|ids| !ids.is_empty()) {
            thread::sleep(Duration::from_millis(10));
        }
        self.job = None;
    }

    /// Whether the host has seen the end of output or Stop closed the job.
    pub fn is_drained(&self) -> bool {
        self.drained || self.job.is_none()
    }

    /// Resizing can itself fill the output pipe. Keep only the last size while reads are paused.
    pub fn resize(&mut self, size: WindowSize) -> io::Result<()> {
        self.resize = Some(dimensions(size)?);
        Ok(())
    }

    fn request(&mut self, request: Request) -> io::Result<()> {
        write_frame(self.pipe.as_mut().ok_or(io::ErrorKind::BrokenPipe)?, &request)
    }

    fn send_input(&mut self, input: &[u8], reading: bool) -> io::Result<()> {
        let writing = !input.is_empty() && !self.writing;
        if (reading || writing)
            && let Some(size) = self.resize.take()
        {
            self.request(Request::Resize(size))?;
        }
        if writing {
            if self.prompt.is_none() {
                // A failed look must never hide programs started by this key or a later one.
                let ids = self.members().unwrap_or_default();
                self.prompt = Some(ids.into_iter().filter_map(|id| Some((id, creation(id)?))).collect());
            }
            self.request(Request::Write(input[..input.len().min(MOST_IN_PIECE)].to_vec()))?;
            self.writing = true;
        }
        Ok(())
    }

    /// An empty output buffer pauses reads. Keep offering the same input until it is accepted.
    pub fn wait(
        &mut self,
        control: Option<&Receiver<()>>,
        output: &mut [u8],
        input: &[u8],
        limit: Option<Duration>,
    ) -> io::Result<Activity> {
        // As on Unix, a pending Stop must beat a key that has not yet gone to the device.
        if control.is_some_and(|wake| !matches!(wake.try_recv(), Err(flume::TryRecvError::Empty))) {
            return Ok(Activity { control: true, ..Activity::default() });
        }
        let mut activity = Activity::default();
        if !self.exited {
            self.send_input(input, !output.is_empty())?;
        }
        if !output.is_empty() && !self.reading && self.pending.is_empty() {
            self.request(Request::Read(output.len().min(MOST_IN_PIECE)))?;
            self.reading = true;
        }
        if output.is_empty() || self.pending.is_empty() {
            let mut select = Selector::new();
            if let Some(control) = control {
                select = select.recv(control, |_| None);
            }
            let select = select.recv(&self.replies, Some);
            let reply = match limit {
                None => select.wait(),
                Some(time) => match select.wait_timeout(time) {
                    Ok(reply) => reply,
                    Err(_) => return Ok(activity),
                },
            };
            match reply {
                None => activity.control = true,
                Some(Ok(Reply::Written(count))) => {
                    activity.written = count;
                    self.writing = false;
                }
                Some(Ok(Reply::Output(bytes))) => {
                    self.reading = false;
                    if bytes.is_empty() {
                        self.drained = true;
                        activity.read = Some(0);
                    }
                    self.pending = bytes.into();
                }
                Some(Ok(Reply::Exit(code))) => {
                    self.exited = true;
                    activity.exit = Some(ExitStatus::from_raw(code));
                }
                _ => return Err(Error::other("lost the terminal host")),
            }
        }
        // A control wakeup can change the room available since the read was requested.
        if !output.is_empty() && !self.pending.is_empty() {
            activity.read = Some(self.pending.read(output)?);
        }
        Ok(activity)
    }

    fn members(&self) -> io::Result<Vec<u32>> {
        let Some(job) = &self.job else { return Ok(Vec::new()) };
        Ok(job.query_process_id_list()?.into_iter().map(|id| id as u32).collect())
    }

    /// Name work in this job alone. A direct launch counts even before its first input.
    pub fn programs(&self) -> io::Result<Vec<String>> {
        self.inspect(false)
    }

    fn end_writers(&self) -> io::Result<Vec<String>> {
        let end = Instant::now() + Duration::from_millis(250);
        let mut names = Vec::new();
        let mut empty = false;
        loop {
            let running = self.inspect(true)?;
            if running.is_empty() && (empty || Instant::now() >= end) {
                names.sort_unstable();
                names.dedup();
                return Ok(names);
            }
            empty = running.is_empty();
            if !empty && Instant::now() >= end {
                return Err(Error::other(format!("Still running: {}", running.join(", "))));
            }
            names.extend(running);
            // Termination is asynchronous, and a writer may have started another one during the scan.
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn inspect(&self, ending: bool) -> io::Result<Vec<String>> {
        if !self.exited && self.prompt.is_none() {
            return Ok(vec![]);
        }
        let ids = self.members()?;
        let mut names = Vec::new();
        for id in ids {
            if id == self.host {
                continue;
            }
            let process = match HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, id) {
                Ok(process) => process,
                Err(co::ERROR::INVALID_PARAMETER) => continue, // Already gone.
                Err(error) => return Err(Error::other(error)),
            };
            if !self.exited
                && let Some(prompt) = &self.prompt
            {
                let start = u64::from(process.GetProcessTimes().map_err(Error::other)?.0);
                if prompt.get(&id) == Some(&start) {
                    continue;
                }
            }
            let path = match process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32) {
                Ok(path) => path,
                // A program can finish between asking for the list and asking for its name.
                Err(_) if process.GetExitCodeProcess().is_ok_and(|code| code != STILL_ACTIVE) => continue,
                Err(co::ERROR::INSUFFICIENT_BUFFER) => format!("process {id}"),
                Err(error) => return Err(Error::other(error)),
            };
            let name = path.rsplit('\\').next().unwrap();
            // The console is created before the shell. A later program with its name is still a job.
            if (name.eq_ignore_ascii_case("conhost.exe") || name.eq_ignore_ascii_case("OpenConsole.exe"))
                && id != self.leader
            {
                let start = u64::from(process.GetProcessTimes().map_err(Error::other)?.0);
                if self.leader_start.is_none_or(|shell| start <= shell) {
                    continue;
                }
            }
            if ending {
                // A process number can be reused. Open the handle first, then verify membership again.
                if let Ok(target) = HPROCESS::OpenProcess(co::PROCESS::TERMINATE, false, id)
                    && self.members()?.contains(&id)
                {
                    let _ = target.TerminateProcess(1);
                }
            }
            names.push(name.to_owned());
        }
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }
}

fn creation(id: u32) -> Option<u64> {
    let process = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, id).ok()?;
    Some(process.GetProcessTimes().ok()?.0.into())
}

/// The private entry point. A closed pipe before the launch message never starts a shell.
pub fn host() -> ExitCode {
    let Ok(Some(start)) = read_frame::<Start>(&mut io::stdin()) else { return ExitCode::FAILURE };
    let options = tty::Options {
        // Alacritty quotes each argument but takes the executable verbatim.
        shell: Some(tty::Shell::new(format!(r#""{}""#, start.program), start.args)),
        escape_args: true,
        working_directory: Some(start.folder),
        env: start.changes,
        ..Default::default()
    };
    let result = tty::new(&options, window(start.size), 0).and_then(|device| {
        let id = device.child_watcher().pid().ok_or_else(Error::last_os_error)?;
        Ok((device, id.get()))
    });
    let started = result.as_ref().map(|(_, id)| *id).map_err(ToString::to_string);
    if write_frame(&mut io::stdout(), &started).is_err() {
        return ExitCode::FAILURE;
    }
    match result.and_then(|(device, _)| serve(device)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[derive(Default)]
struct Pending {
    read: usize,
    input: Vec<u8>,
    resize: Option<[u16; 2]>,
}

fn serve(mut device: tty::Pty) -> io::Result<()> {
    let poll = Arc::new(Poller::new()?);
    device.child_watcher().register(&poll, Event::readable(1));
    device.reader().register(&poll, Event::readable(2), PollMode::Level);
    let requests = Arc::new(Mutex::new(Pending::default()));
    let incoming = requests.clone();
    let wake = poll.clone();
    thread::spawn(move || {
        while let Ok(Some(request)) = read_frame(&mut io::stdin()) {
            {
                let mut pending = incoming.lock().unwrap();
                match request {
                    Request::Read(count) => pending.read = count,
                    Request::Write(bytes) => pending.input = bytes,
                    Request::Resize(size) => pending.resize = Some(size),
                }
            }
            if wake.notify().is_err() {
                break;
            }
        }
        std::process::exit(1);
    });

    let mut events = Events::new();
    let mut output = [0; MOST_IN_PIECE];
    let mut exited = false;
    let mut quiet = None;
    let mut open = Pending::default();
    loop {
        let asked = std::mem::take(&mut *requests.lock().unwrap());
        if asked.read != 0 {
            open.read = asked.read;
        }
        if !asked.input.is_empty() {
            open.input = asked.input;
        }
        if let Some(size) = asked.resize {
            device.on_resize(window(size));
        }
        if !exited && let Some(ChildEvent::Exited(status)) = device.next_child_event() {
            let code = status.and_then(|status| status.code()).ok_or_else(|| Error::other("no exit status"))?;
            write_frame(&mut io::stdout(), &Reply::Exit(code as u32))?;
            exited = true;
        }
        if !exited && !open.input.is_empty() {
            let written = device.writer().write(&open.input)?;
            if written == 0 {
                device.writer().register(&poll, Event::writable(3), PollMode::Oneshot);
            } else {
                open.input.clear();
                write_frame(&mut io::stdout(), &Reply::Written(written))?;
            }
        }
        if open.read != 0 {
            let count = device.reader().read(&mut output[..open.read])?;
            if count != 0 {
                write_frame(&mut io::stdout(), &Reply::Output(output[..count].to_vec()))?;
                open.read = 0;
                quiet = None;
            } else if exited {
                // Zero can just mean "try later". Count quiet time only while a read is wanted.
                let end = quiet.get_or_insert_with(|| Instant::now() + Duration::from_millis(250));
                if Instant::now() >= *end {
                    return write_frame(&mut io::stdout(), &Reply::Output(Vec::new()));
                }
            }
        }
        events.clear();
        poll.wait(&mut events, quiet.map(|end| end.saturating_duration_since(Instant::now())))?;
    }
}
