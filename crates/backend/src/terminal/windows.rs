//! One host owns the pseudo console. The backend alone holds its job open, so even a stuck console
//! and all its programs go away together on Stop or if the backend dies.

mod launch;

pub use alacritty_terminal::event::WindowSize;
pub use launch::Launch;

use alacritty_terminal::event::OnResize;
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite};
use flume::{Receiver, Selector};
use launch::SHELLS;
use polling::{Event, Events, PollMode, Poller};
use protocol::ToolCommand;
use protocol::frame::{read_frame, write_frame};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{self, Error, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitCode, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, thread};
use win32job::{ExtendedLimitInfo, Job};
use winsafe::{GetSystemDirectory, HPROCESS, co};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const CHUNK: usize = 32 * 1024;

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
    Started(Result<u32, String>),
    Output(Vec<u8>),
    Written(usize),
    Exit(u32),
}

/// Assign the waiting host before the final check of trust. Only the private pipe can release it.
pub fn start(
    root: &Path,
    folder: &Path,
    launch: Launch,
    changes: HashMap<String, Option<String>>,
    size: WindowSize,
    register: impl FnOnce(u32) -> io::Result<()>,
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
    let project = root.canonicalize()?;
    let directory = folder.canonicalize()?;
    if !directory.starts_with(&project) {
        return Err(Error::other("the terminal folder is outside the project"));
    }
    // Without FILE_SHARE_DELETE neither directory can be replaced until CreateProcessW has returned.
    let mut hold = OpenOptions::new();
    hold.read(true).share_mode(1 | 2).custom_flags(0x02000000); // FILE_FLAG_BACKUP_SEMANTICS opens a directory.
    let _root = hold.open(&project)?;
    let _folder = hold.open(&directory)?;

    let executable = env::current_exe()?;
    let mut host = Command::new(&executable);
    host.arg("--terminal-host")
        .current_dir(executable.parent().unwrap())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());

    // Alacritty can add variables but cannot remove them. Never give the host a project's DLL search path.
    let mut variables = HashMap::new();
    for (name, value) in changes {
        if name.is_empty() || name.contains(['=', '\0']) || value.as_ref().is_some_and(|v| v.contains('\0')) {
            return Err(Error::other("invalid terminal environment"));
        }
        if let Some(value) = value {
            variables.insert(name.to_ascii_uppercase(), value);
        } else {
            host.env_remove(name);
        }
    }
    variables.insert("TERM".into(), "xterm-256color".into());
    variables.insert("COLORTERM".into(), "truecolor".into());
    let start = Start { folder: dunce::simplified(&directory).into(), program, args, changes: variables, size };

    let job = Job::create_with_limit_info(ExtendedLimitInfo::new().limit_kill_on_job_close())?;
    let mut child = host.spawn()?;
    job.assign_process(child.as_raw_handle() as isize)?;
    register(child.id())?;
    if root.canonicalize()? != project || folder.canonicalize()? != directory {
        return Err(Error::other("the terminal folder changed while starting"));
    }
    let mut pipe = child.stdin.take().unwrap();
    write_frame(&mut pipe, &start)?;
    let mut output = child.stdout.take().unwrap();
    let (send, replies) = flume::bounded(3);
    thread::spawn(move || {
        while let Ok(Some(reply)) = read_frame(&mut output) {
            if send.send(reply).is_err() {
                break;
            }
        }
    });
    let Ok(Reply::Started(result)) = replies.recv_timeout(Duration::from_secs(10)) else {
        return Err(Error::other("the terminal host did not start"));
    };
    Ok(Terminal {
        job: Some(job),
        host: child.id(),
        leader: result.map_err(Error::other)?,
        pipe,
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
    pipe: ChildStdin,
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

impl Terminal {
    /// The shell or program's own process number.
    pub fn leader(&self) -> u32 {
        self.leader
    }

    /// End just this tab, even if the host is stuck writing or resizing.
    /// Closing a job is immediate. On natural exit, drain the host before calling this.
    pub fn stop(&mut self, _pause: impl FnMut(&mut Self, Duration)) -> io::Result<Vec<String>> {
        self.job = None;
        Ok(vec![])
    }

    /// Whether the host has seen the end of output or Stop closed the job.
    pub fn is_drained(&self) -> bool {
        self.drained || self.job.is_none()
    }

    /// Send the new cell counts to ConPTY.
    pub fn resize(&self, size: WindowSize) -> io::Result<()> {
        write_frame(&mut &self.pipe, &Request::Resize(dimensions(size)?))
    }

    /// An empty output buffer pauses reads. Keep offering the same input until it is accepted.
    pub fn wait(
        &mut self,
        control: Option<&Receiver<()>>,
        output: &mut [u8],
        input: &[u8],
        limit: Option<Duration>,
    ) -> io::Result<Activity> {
        let mut activity = Activity::default();
        if !input.is_empty() && !self.writing {
            if self.prompt.is_none() {
                // A failed look must never hide programs started by this key or a later one.
                let ids = self.members().unwrap_or_default();
                self.prompt = Some(ids.into_iter().filter_map(|id| Some((id, creation(id)?))).collect());
            }
            write_frame(&mut self.pipe, &Request::Write(input[..input.len().min(CHUNK)].to_vec()))?;
            self.writing = true;
        }
        if !output.is_empty() && !self.reading && self.pending.is_empty() {
            write_frame(&mut self.pipe, &Request::Read(output.len().min(CHUNK)))?;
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
                Some(Ok(Reply::Exit(code))) => activity.exit = Some(ExitStatus::from_raw(code)),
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
        let Some(prompt) = &self.prompt else { return Ok(vec![]) };
        let ids = self.members()?;
        let replaced = prompt.contains_key(&self.leader) && !ids.contains(&self.leader);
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
            let start = u64::from(process.GetProcessTimes().map_err(Error::other)?.0);
            if prompt.get(&id) == Some(&start) {
                continue;
            }
            let path = process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32).map_err(Error::other)?;
            let name = path.rsplit('\\').next().unwrap();
            let lower = name.to_ascii_lowercase();
            let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
            if matches!(stem, "conhost" | "openconsole")
                || (replaced && (SHELLS.contains(&stem) || matches!(stem, "cmd" | "powershell")))
            {
                continue;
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
    if write_frame(&mut io::stdout(), &Reply::Started(started)).is_err() {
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
    let mut output = [0; CHUNK];
    let mut exited = false;
    let mut quiet = None;
    let mut pending = Pending::default();
    loop {
        let next = std::mem::take(&mut *requests.lock().unwrap());
        if next.read != 0 {
            pending.read = next.read;
        }
        if !next.input.is_empty() {
            pending.input = next.input;
        }
        if let Some(size) = next.resize {
            device.on_resize(window(size));
        }
        if !exited && let Some(ChildEvent::Exited(status)) = device.next_child_event() {
            let code = status.and_then(|status| status.code()).ok_or_else(|| Error::other("no exit status"))?;
            write_frame(&mut io::stdout(), &Reply::Exit(code as u32))?;
            exited = true;
        }
        if !exited && !pending.input.is_empty() {
            let written = device.writer().write(&pending.input)?;
            if written == 0 {
                device.writer().register(&poll, Event::writable(3), PollMode::Oneshot);
            } else {
                pending.input.clear();
                write_frame(&mut io::stdout(), &Reply::Written(written))?;
            }
        }
        if pending.read != 0 {
            let count = device.reader().read(&mut output[..pending.read])?;
            if count != 0 {
                write_frame(&mut io::stdout(), &Reply::Output(output[..count].to_vec()))?;
                pending.read = 0;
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
