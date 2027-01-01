//! The real PowerShell prompt behind the same backend pipe as on Unix. Console output includes
//! screen updates and echoed commands, so look for what only the program could have printed.

use super::*;

pub fn run() {
    flow();
    numbers();
    cancelled_after_registration();
    bad_data();
    starts();
    changed_folder();
    environment();
    replaced_folder();
    slow_window();
    late_window();
    busy_and_idle();
    full_in_both_directions();
    job_after_shell();
    printing_after_shell(false);
    printing_after_shell(true);
    end_of_backend();
}

pub(super) fn configure(command: &mut Command, home: &Path) {
    let system = winsafe::GetSystemDirectory().unwrap();
    command
        .env("USERPROFILE", home)
        .env("HOME", home)
        .env("APPDATA", home)
        .env("LOCALAPPDATA", home)
        .env("PATH", system)
        .env("SUPEREDIT_TEST_HOST_GATE", home)
        .env("TEST_NODE", backend::find_tool("node", &[]).unwrap().program)
        .env("TEST_TOOL", env::current_exe().unwrap())
        .env_remove("RUSTUP_AUTO_INSTALL");
}

/// Pause before the real host takes the request. The dispatcher must still handle Stop and input.
pub fn wait_if_asked() {
    if let Some(home) = env::var_os("SUPEREDIT_TEST_HOST_GATE").map(PathBuf::from)
        && home.join("pause").exists()
    {
        fs::write(home.join("waiting"), "").unwrap();
        while home.join("pause").exists() {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Window {
    fn request(&mut self) -> u64 {
        let id = self.interface.request(Request::StartTerminal { size: SIZE });
        self.shells.insert(id, Shell::default());
        id
    }

    pub(super) fn start(&mut self, program: &str) -> u64 {
        let id = self.request();
        self.run(id, program);
        id
    }

    fn run(&mut self, id: u64, program: &str) {
        let shell = terminal::shell().unwrap().program;
        let Ok(Response::TerminalStarted { shell: started, left_out }) = self.interface.answer(id) else {
            panic!("no terminal");
        };
        // Only an environment that is broken is left out.
        let place = self.folder.join(".venv");
        assert_eq!((started, left_out.is_some()), (shell, place.exists() && !place.join("pyvenv.cfg").exists()));
        self.read_until(id, "PS ");
        // Keep the marker out of the command that the console echoes.
        let script = format!("script{id}");
        fs::write(self.folder.join(&script), format!("Write-Output 'SCRIPTSTARTED'\n{program}")).unwrap();
        self.tell(id, TerminalAction::Input(format!("iex ([IO.File]::ReadAllText('{script}'))\r").into()));
        self.read_until(id, "SCRIPTSTARTED");
    }

    fn contains(&self, id: u64, text: &str) -> bool {
        String::from_utf8_lossy(&self.shells[&id].output).contains(text)
    }
}

fn starts() {
    let mut window = Window::open("slow-host");
    fs::write(window.home("pause"), "").unwrap();
    let folder = window.folder.clone();
    for action in ["stop", "distrust", "start"] {
        window.interface.open(&folder, true);
        let id = window.request();
        let start = Instant::now();
        while !window.home("waiting").exists() {
            assert!(start.elapsed() < PATIENCE);
            thread::sleep(Duration::from_millis(10));
        }
        fs::remove_file(window.home("waiting")).unwrap();
        let running = window.interface.ask(Request::Running { terminals: vec![id] });
        assert_eq!(running, Ok(Response::Running { programs: vec![] }));
        window.tell(id, TerminalAction::Registered);
        window.tell(id, TerminalAction::Input(b"exit 9\r".to_vec()));
        match action {
            "stop" => window.tell(id, TerminalAction::Stop),
            "distrust" => window.interface.open(&folder, false),
            _ => {
                for columns in [90, 120] {
                    window.tell(id, TerminalAction::Resize(TerminalSize { columns, ..SIZE }));
                }
                assert!(window.interface.ask(Request::ReadDir { path: text_of(&folder) }).is_ok());
                fs::remove_file(window.home("pause")).unwrap();
                window.run(id, "if ([Console]::WindowWidth -eq 120) { exit 6 }; exit 1");
                assert_eq!(window.finish(id), ended(6));
                continue;
            }
        }
        let reason = "the terminal start was cancelled".to_string();
        assert_eq!(window.interface.answer(id), Err(Failure::Failed(reason.clone())));
        assert_eq!(window.finish(id), (None, reason));
        if action == "distrust" {
            assert_eq!(window.interface.ask(Request::StartTerminal { size: SIZE }), Err(Failure::Untrusted));
        }
    }
    window.close();
}

fn changed_folder() {
    let mut window = Window::open("folder-change");
    let first = window.folder.clone();
    let other = empty_folder("other-project");
    for (next, trusted) in [(&first, false), (&first, true), (&other, true)] {
        let id = window.start("'WAITING'; [Console]::ReadLine()");
        window.read_until(id, "WAITING");
        window.interface.open(next, trusted);
        assert_eq!(window.finish(id), ended(None));
        if !trusted {
            window.interface.open(&first, true);
        }
    }
    window.folder = other;
    let id = window.start("if ((Split-Path -Leaf $pwd) -eq 'other-project') { exit 4 }; exit 1");
    assert_eq!(window.finish(id), ended(4));
    window.close();
}

fn environment() {
    let mut window = Window::open("project-environment");
    let place = window.folder.join(".venv");
    let scripts = place.join("Scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(scripts.join("python.exe"), "").unwrap();
    fs::create_dir(window.home("zig")).unwrap();
    fs::write(window.home("zig/zig.exe"), "").unwrap();
    let file = window.home(".config/superedit/tools.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let settings = serde_json::json!({
        "rustup": [env::current_exe().unwrap(), "--rustup"],
        "zig": [window.home("zig/zig.exe")],
    });
    fs::write(file, settings.to_string()).unwrap();
    let id = window.start("if (!$env:VIRTUAL_ENV -and !$env:RUSTUP_TOOLCHAIN -and ($env:PATH -split ';')[0].EndsWith('\\zig')) { exit 5 }; exit 1");
    assert_eq!(window.finish(id), ended(5));
    fs::write(place.join("pyvenv.cfg"), format!("home = {}\n", window.folder.display())).unwrap();
    let id = window.start(
        r"
        $folders = $env:PATH -split ';'
        if ($env:VIRTUAL_ENV -eq (Join-Path $pwd .venv) -and $folders[0] -eq (Join-Path $env:VIRTUAL_ENV Scripts) -and
            $folders[1].EndsWith('\zig') -and !$env:RUSTUP_TOOLCHAIN -and !$env:RUSTUP_AUTO_INSTALL) { exit 6 }
        exit 1",
    );
    assert_eq!(window.finish(id), ended(6));
    assert!(!window.folder.join("asked-rustup").exists());
    window.close();
}

fn slow_window() {
    let mut window = Window::open("slow-window");
    let id = window.start(
        r"
        $block = ('x' * 63 + [char]10) * 1024
        for ($i=0; $i -lt 64; $i++) { [Console]::Write($block) }
        'LAST3141'
        exit 7",
    );
    while window.shells[&id].end.is_none() {
        window.fill(id);
        window.confirm(id);
    }
    assert_eq!(window.shells[&id].end, Some(ended(7)));
    assert!(window.shells[&id].received >= 4 << 20);
    assert!(window.contains(id, "LAST3141"));
    window.close();
}

fn save_on_hangup(window: &Window) {
    fs::write(
        window.folder.join("save.js"),
        "const fs = require('fs');
         process.on('SIGHUP', () => { fs.writeFileSync('saved', 'yes'); process.exit() });
         setInterval(() => { if (process.argv[2]) console.log('TICK') }, 25);
         fs.writeFileSync('node', String(process.pid))",
    )
    .unwrap();
}

fn late_window() {
    let mut window = Window::open("late-window");
    save_on_hangup(&window);
    let id = window.start(
        "Start-Process -NoNewWindow $env:TEST_TOOL -ArgumentList '--listen'
         Start-Process -NoNewWindow $env:TEST_NODE -ArgumentList 'save.js'
         while (!(Test-Path listening) -or !(Test-Path node)) { Start-Sleep -Milliseconds 10 }
         [IO.File]::WriteAllText('pid', $PID)
         'PIDWRITTEN'
         [Console]::Write('x' * 400000)
         'TAIL3141'
         exit 8",
    );
    window.read_until(id, "PIDWRITTEN");
    window.fill(id);
    let pid = fs::read_to_string(window.folder.join("pid")).unwrap().parse().unwrap();
    crate::windows::gone(&[pid]);
    // Hold the receipt back longer than the time allowed for continuous printing.
    thread::sleep(Duration::from_millis(1650));
    assert!(window.shells[&id].end.is_none());
    // The shell is gone. No more keys may reach the program it left behind.
    window.tell(id, TerminalAction::Input(b"late\r".to_vec()));
    window.confirm(id);
    assert_eq!(window.finish(id), ended(8));
    assert!(window.contains(id, "TAIL3141"));
    assert!(!window.folder.join("stolen").exists());
    assert_eq!(fs::read_to_string(window.folder.join("saved")).unwrap(), "yes");
    window.close();
}

fn busy_and_idle() {
    let mut window = Window::open("two-shells");
    let idle = window.start("'ASKING'; $line = [Console]::ReadLine(); Write-Output ('<' + $line + '>'); exit 3");
    window.read_until(idle, "ASKING");
    // The second console's helper must not appear alongside the user's programs.
    let flood = window.start(
        "Start-Process -WindowStyle Hidden $env:TEST_TOOL -ArgumentList '--tree'
         while (!(Test-Path ids)) { Start-Sleep -Milliseconds 10 }
         & $env:TEST_TOOL --flood",
    );
    window.fill(flood);
    let tool = env::current_exe().unwrap();
    let name = tool.file_name().unwrap().to_str().unwrap().to_owned();
    let ask = Request::Running { terminals: vec![idle, flood, 999] };
    let expected = Ok(Response::Running { programs: vec![(flood, name)] });
    let start = Instant::now();
    while window.interface.ask(ask.clone()) != expected {
        assert!(start.elapsed() < PATIENCE);
    }
    window.tell(idle, TerminalAction::Input(b"hello\r".to_vec()));
    assert_eq!(window.finish(idle), ended(3));
    assert!(window.contains(idle, "<hello>"));
    window.tell(flood, TerminalAction::Input(vec![b'x'; MOST_TERMINAL_INPUT]));
    window.tell(flood, TerminalAction::Stop);
    while window.shells[&flood].end.is_none() {
        window.receive();
    }
    assert_eq!(window.shells[&flood].end, Some(ended(None)));
    assert_eq!(window.interface.ask(ask), Ok(Response::Running { programs: vec![] }));
    window.close();
}

fn full_in_both_directions() {
    let mut window = Window::open("full");
    let id = window.start(
        r"
        'READY'
        [Console]::Write('x' * 1500000)
        $line = [Console]::ReadLine()
        if ($line -eq 'hello' -and [Console]::WindowWidth -eq 120) {exit 4}
        exit 1",
    );
    window.read_until(id, "READY");
    window.fill(id);
    window.tell(id, TerminalAction::Input(vec![b'x'; MOST_TERMINAL_INPUT + 1]));
    window.tell(id, TerminalAction::Resize(TerminalSize { columns: 120, rows: 40, ..SIZE }));
    window.tell(id, TerminalAction::Input(b"hello\r".to_vec()));
    window.interface.wait_for(|event| *event == Event::InputRefused { id });
    assert_eq!(window.interface.save(&window.folder.join("file"), "text", None), saved("text"));
    window.confirm(id);
    assert_eq!(window.finish(id), ended(4));
    window.close();
}

fn end_of_backend() {
    let mut window = Window::open("backend-ends");
    let id = window.start("& $env:TEST_TOOL --tree");
    let ids = crate::windows::tree(&window.folder);
    window.tell(id, TerminalAction::Input(vec![b'x'; MOST_TERMINAL_INPUT]));
    window.close();
    crate::windows::gone(&ids);
}

fn replaced_folder() {
    let mut window = Window::open("replaced-folder");
    let link = window.folder.join("approved");
    fs::create_dir(&link).unwrap();
    window.interface.open(&link, true);
    let other = empty_folder("outside");
    fs::remove_dir(&link).unwrap();
    assert!(Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(&other).status().unwrap().success());
    let id = window.request();
    let reason = format!("the folder is reached through a link. Open {} instead", other.display());
    assert_eq!(window.interface.answer(id), Err(Failure::Failed(reason.clone())));
    assert_eq!(window.finish(id), (None, reason));
    window.close();
    fs::remove_dir(link).unwrap();
}

fn job_after_shell() {
    let mut window = Window::open("after-shell");
    let id = window.start("Start-Process -NoNewWindow $env:TEST_TOOL -ArgumentList '--tree'; while (!(Test-Path ids)) { Start-Sleep -Milliseconds 10 }; 'DONE3141'; exit 5");
    assert_eq!(window.finish(id), ended(5));
    assert!(window.contains(id, "DONE3141"));
    let numbers = fs::read_to_string(window.folder.join("ids")).unwrap();
    let ids: Vec<_> = numbers.split_whitespace().map(|id| id.parse().unwrap()).collect();
    crate::windows::gone(&ids);
    window.close();
}

fn printing_after_shell(paused: bool) {
    let mut window = Window::open(if paused { "paused-after-shell" } else { "printing-after-shell" });
    save_on_hangup(&window);
    let id = window.start(
        "[IO.File]::WriteAllText('shell', $PID)
         Start-Process -NoNewWindow $env:TEST_NODE -ArgumentList 'save.js tick'
         while (!(Test-Path node)) { Start-Sleep -Milliseconds 10 }
         'LAST3141'
         exit 7",
    );
    window.read_until(id, "LAST3141");
    let pid = |file| fs::read_to_string(window.folder.join(file)).unwrap().parse::<u32>().unwrap();
    let ticker = pid("node");
    crate::windows::gone(&[pid("shell")]);
    window.shells.get_mut(&id).unwrap().output.clear();
    window.read_until(id, "TICK");
    let running = window.interface.ask(Request::Running { terminals: vec![id] });
    if paused {
        window.fill(id);
        thread::sleep(Duration::from_millis(1650));
        assert_eq!(window.interface.ask(Request::Running { terminals: vec![id] }), running);
        window.confirm(id);
    }
    let start = Instant::now();
    while window.shells[&id].end.is_none() {
        assert!(start.elapsed() < Duration::from_secs(5), "still printing, Running reported {running:?}");
        window.receive();
        window.confirm(id);
    }
    let name = "node.exe".to_string();
    assert_eq!(running, Ok(Response::Running { programs: vec![(id, name.clone())] }));
    let (code, reason) = window.finish(id);
    assert_eq!(code, Some(7));
    assert!(reason.contains(&name) && reason.contains("output may be missing"), "{reason}");
    crate::windows::gone(&[ticker]);
    assert_eq!(fs::read_to_string(window.folder.join("saved")).unwrap(), "yes");
    window.close();
}
