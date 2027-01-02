//! When the local history is recorded, and that nobody waits for it. What is in a recording is tried in the crate `git`.
//!
//! The backend runs in a process of its own, where Git sees only the settings of the test.

use crate::git::{Home, to_undo};
use crate::support::{Interface, PATIENCE, saved, stamp, text_of};
use crate::{end, start};
use protocol::{Event, Failure, HistoryRequest, Request, Response, ToolState, Version};
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

pub const TESTS: [(&str, fn()); 8] = [
    ("what_is_left_out_gets_no_new_version_and_clearing_leaves_only_the_folder_as_it_is", left_out_and_cleared),
    ("a_deleted_file_comes_back_for_the_user_alone_and_never_over_something_or_through_a_link", put_back),
    ("the_text_that_an_undo_replaces_is_kept_first_or_the_reason_is_told", kept_before_undo),
    ("a_trusted_folder_is_recorded_when_it_is_opened_saved_or_changed", every_occasion),
    ("changes_without_a_pause_are_recorded_once_a_minute", no_pause),
    ("nothing_is_recorded_without_trust_or_without_a_place", nothing_recorded),
    ("a_recording_that_fails_is_told_until_one_has_worked", failure),
    ("a_recording_does_not_cause_another_one", state_folder_in_the_project),
];

#[cfg(unix)]
pub const ONLY_ON_UNIX: [(&str, fn()); 7] = [
    ("a_put_back_that_stops_in_the_middle_leaves_the_file_to_be_put_back_again", put_back_that_stops),
    ("the_watcher_rechecks_replacements_with_the_same_file_details", same_details),
    ("a_recording_is_not_tried_again_without_trust", trust_taken_back),
    ("a_question_right_after_a_save_waits_for_its_recording", question_after_a_save),
    ("a_recording_is_tried_twice", tried_twice),
    ("another_folder_waits_for_no_recording_and_hears_nothing_of_it", other_folder),
    ("the_end_of_the_backend_waits_for_no_recording", end_of_the_backend),
];

/// Where the history of a test is.
fn state(home: &Home) -> PathBuf {
    let state = home.0.join("state");
    fs::create_dir_all(&state).unwrap();
    state
}

fn open(interface: &mut Interface, folder: &Path, trusted: bool, state: &Path) {
    let request =
        Request::OpenFolder { path: text_of(folder), trusted, chosen: Vec::new(), history: Some(text_of(state)) };
    assert_eq!(interface.ask(request), Ok(Response::Done));
}

fn is_about_history(event: &Event) -> bool {
    matches!(event, Event::Tool { name, .. } if name == "local history")
}

/// Waits for the end of a recording, and returns how it went.
pub fn next_state(interface: &mut Interface) -> ToolState {
    match interface.wait_for(is_about_history) {
        Event::Tool { state, .. } => state,
        other => panic!("{other:?}"),
    }
}

fn versions_of(interface: &mut Interface, request: HistoryRequest) -> Vec<Version> {
    match interface.ask(Request::History(request)) {
        Ok(Response::Versions(versions)) => versions,
        other => panic!("{other:?}"),
    }
}

/// The texts of a file over time, the newest first.
fn texts(interface: &mut Interface, file: &Path) -> Vec<String> {
    let versions = versions_of(interface, HistoryRequest::Versions { path: text_of(file), text: None });
    let read = |Version { at, path, .. }| match interface.ask(Request::History(HistoryRequest::Read { at, path })) {
        Ok(Response::File { text, stamp: its_stamp, .. }) => {
            assert_eq!(its_stamp, stamp(&text));
            text
        }
        other => panic!("{other:?}"),
    };
    versions.into_iter().map(read).collect()
}

/// The files that are gone, once a recording has noticed one.
pub fn gone(interface: &mut Interface) -> Vec<Version> {
    loop {
        let gone = versions_of(interface, HistoryRequest::Deleted);
        if !gone.is_empty() {
            return gone;
        }
        assert_eq!(next_state(interface), ToolState::Ready);
    }
}

#[cfg(unix)]
fn rights(file: &Path) -> u32 {
    std::os::unix::fs::PermissionsExt::mode(&fs::metadata(file).unwrap().permissions()) & 0o777
}

fn every_occasion() {
    let home = Home::new("history-occasions", "");
    let project = home.repository("project");
    let (file, picture) = (project.join("file"), project.join("picture"));
    // Large enough to count, because Git gives the size in whole KiB.
    let pixels: Vec<_> = (0..4000_u32).map(|number| (number * number / 7) as u8).collect();
    fs::write(&picture, &pixels).unwrap();
    fs::write(project.join(".gitignore"), "*.log\n").unwrap();
    fs::write(project.join("ignored.log"), "").unwrap();
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert_eq!(texts(&mut interface, &file), ["a\nb\nc\n"]);

    // Another program could write over it at any moment.
    assert_eq!(interface.save(&file, "saved", Some(stamp("a\nb\nc\n"))), saved("saved"));
    assert_eq!(texts(&mut interface, &file), ["saved", "a\nb\nc\n"]);

    // What the window shows is no version to go back to, and a file without versions has none for a reason.
    let mut ask = |name: &str, text: Option<&str>| {
        let path = text_of(&project.join(name));
        interface.ask(Request::History(HistoryRequest::Versions { path, text: text.map(String::from) }))
    };
    let answer = ask("file", Some("saved"));
    assert!(matches!(&answer, Ok(Response::Versions(versions)) if versions.len() == 1), "{answer:?}");
    let beside = text_of(&project.with_file_name("beside"));
    for (name, reason) in [("ignored.log", "rule `*.log` in .gitignore, line 1"), (&*beside, "not in the open folder")]
    {
        let answer = ask(name, Some(""));
        assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains(reason)), "{answer:?}");
    }

    fs::write(&file, "by another program").unwrap();
    while texts(&mut interface, &file).len() < 3 {
        assert_eq!(next_state(&mut interface), ToolState::Ready);
    }
    assert_eq!(texts(&mut interface, &file), ["by another program", "saved", "a\nb\nc\n"]);

    fs::remove_file(&picture).unwrap();
    let deleted = gone(&mut interface);
    let [Version { at, path, .. }] = &deleted[..] else { panic!("{deleted:?}") };
    assert_eq!(*path, text_of(&picture));
    let request = HistoryRequest::Read { at: at.clone(), path: path.clone() };
    let answer = interface.ask(Request::History(request));
    assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("picture")), "{answer:?}");
    // It is no text, and comes back all the same, but only once.
    let mut put_back =
        || interface.ask(Request::History(HistoryRequest::PutBack { at: at.clone(), path: path.clone() }));
    assert_eq!((put_back(), fs::read(&picture).unwrap()), (Ok(Response::Done), pixels));
    assert!(matches!(put_back(), Err(Failure::Unsupported(why)) if why.contains("has its name")));
    #[cfg(unix)]
    assert_eq!(rights(&picture), 0o600);

    // What was recorded before a rule left the file out is still listed.
    fs::write(project.join(".gitignore"), "picture\n").unwrap();
    let request = HistoryRequest::Versions { path: text_of(&picture), text: None };
    assert!(!versions_of(&mut interface, request).is_empty());

    // A window may still show the list from before a file became a link. Nothing of it is read any more.
    #[cfg(unix)]
    {
        let listed = versions_of(&mut interface, HistoryRequest::Versions { path: text_of(&file), text: None });
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("picture", &file).unwrap();
        let Version { at, path, .. } = listed[0].clone();
        let answer = interface.ask(Request::History(HistoryRequest::Read { at, path }));
        assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("a link leads")), "{answer:?}");
    }
    end(child, interface);
}

/// An agent can write for hours.
fn no_pause() {
    let home = Home::new("history-no-pause", "");
    let project = home.repository("project");
    let file = project.join("file");
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state(&home));
    next_state(&mut interface);
    // If the machine is busy, the test itself makes a pause, and must begin again.
    let has_waited = (0..20).any(|_| {
        let start = Instant::now();
        let (mut last, mut longest_pause) = (start, Duration::ZERO);
        while !interface.news.iter().any(is_about_history) {
            fs::write(&file, format!("{:?}", start.elapsed())).unwrap();
            longest_pause = longest_pause.max(last.elapsed());
            last = Instant::now();
            thread::sleep(Duration::from_millis(100));
            interface.has_news();
            assert!(start.elapsed() < Duration::from_secs(60) + PATIENCE, "nothing was recorded");
        }
        interface.news.clear();
        // The news takes a moment to arrive, so the one that is under way can be from before the start.
        longest_pause < Duration::from_secs(2) && start.elapsed() > Duration::from_secs(50)
    });
    assert!(has_waited);
    end(child, interface);
}

fn kept_before_undo() {
    let home = Home::new("history-kept", "");
    let project = home.repository("project");
    let file = project.join("file");
    fs::write(project.join(".gitignore"), "*.log\n").unwrap();
    fs::write(project.join("ignored.log"), "ignored").unwrap();
    home.git(&project, &["add", "--force", "ignored.log"]);
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    // Nobody has recorded this yet, and nobody waits for the pause.
    fs::write(&file, "an hour of work").unwrap();
    let seen = to_undo(&mut interface, &file);
    let keep = |file: &Path, stamp| Request::History(HistoryRequest::Keep { path: text_of(file), stamp });
    assert_eq!(interface.ask(keep(&file, seen.file.unwrap())), Ok(Response::Done));
    let request = Request::UndoFile { path: text_of(&file), seen: Some(seen) };
    assert_eq!(interface.ask(request), Ok(Response::Done));
    assert!(texts(&mut interface, &file).contains(&"an hour of work".into()));

    // What is there by now is another text than the one that would go.
    assert_eq!(interface.ask(keep(&file, stamp("an hour of work"))), Err(Failure::Stale));
    let mut refusal = |name: &str, stamp| match interface.ask(keep(&project.join(name), stamp)) {
        Err(Failure::Unsupported(reason)) => reason,
        other => panic!("{other:?}"),
    };
    let outside = home.0.join("beside");
    fs::write(&outside, "text").unwrap();
    assert!(refusal(&text_of(&outside), stamp("text")).contains("not in the open folder"));
    // The list would name it, but nothing of it could be shown.
    fs::write(project.join("picture"), "\0").unwrap();
    assert!(refusal("picture", stamp("\0")).contains("not like text"));

    interface.ask(Request::History(HistoryRequest::LeaveOut { path: text_of(&file), leave: true })).unwrap();
    fs::write(&file, "a secret").unwrap();
    let answer = interface.ask(keep(&file, stamp("a secret")));
    assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("left out")), "{answer:?}");

    // The stamp of a file that a link leads to also names its place.
    #[cfg(unix)]
    {
        let link = home.0.join("link");
        std::os::unix::fs::symlink(&project, &link).unwrap();
        open(&mut interface, &link, true, &state(&home));
        fs::write(project.join("other"), "text").unwrap();
        let other = link.join("other");
        let seen = crate::support::stamp_at(&other, "text");
        assert_eq!(interface.ask(keep(&other, seen)), Ok(Response::Done));
    }
    end(child, interface);
}

fn nothing_recorded() {
    let home = Home::new("history-untrusted", "");
    let project = home.repository("project");
    let (child, mut interface) = home.backend();
    let state = state(&home);
    let deleted = || Request::History(HistoryRequest::Deleted);
    let mut old = "a\nb\nc\n";
    for new in ["not trusted", "not wanted"] {
        if new == "not trusted" {
            open(&mut interface, &project, false, &state);
            assert_eq!(interface.ask(deleted()), Err(Failure::Untrusted));
        } else {
            interface.open(&project, true);
            assert!(matches!(interface.ask(deleted()), Err(Failure::Unsupported(_))));
        }
        let file = project.join("file");
        assert_eq!(interface.save(&file, new, Some(stamp(old))), saved(new));
        let told = Event::FileChanged { path: text_of(&file), stamp: Some(stamp(new)) };
        interface.wait_for(|event| *event == told);
        old = new;
    }
    end(child, interface);
    assert!(!state.join("history").exists());
}

fn failure() {
    let home = Home::new("history-failure", "");
    let project = home.repository("project");
    let state = state(&home);
    fs::write(state.join("history"), "in the way").unwrap();
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state);
    let first = next_state(&mut interface);
    assert!(matches!(&first, ToolState::Stopped { last_error } if !last_error.is_empty()), "{first:?}");
    let answer = interface.ask(Request::History(HistoryRequest::Deleted));
    assert!(matches!(answer, Err(Failure::Failed(_))), "{answer:?}");

    fs::remove_file(state.join("history")).unwrap();
    fs::write(project.join("file"), "changed").unwrap();
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert_eq!(texts(&mut interface, &project.join("file")), ["changed"]);
    end(child, interface);

    let (child, mut interface) = start(home.command().env("PATH", "/nowhere"));
    open(&mut interface, &project, true, &state);
    let without_git = next_state(&mut interface);
    assert!(matches!(&without_git, ToolState::Missing { hint } if hint.contains("git-scm.com")), "{without_git:?}");
    end(child, interface);
}

/// Someone may open their home folder. Each recording writes files in there.
fn state_folder_in_the_project() {
    let home = Home::new("history-inside", "");
    let project = home.repository("project");
    let mut state = project.join("state");
    fs::create_dir(&state).unwrap();
    // The two paths need not look alike.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&project, home.0.join("link")).unwrap();
        state = home.0.join("link/state");
    }
    state = PathBuf::from(text_of(&state));
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state);
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    // Longer than the pause before a recording.
    thread::sleep(Duration::from_secs(6));
    interface.has_news();
    assert!(!interface.news.iter().any(is_about_history));
    fs::write(project.join("file"), "changed").unwrap();
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    end(child, interface);
}

/// A backend for which `script` stands before each call of Git. In it, `$*` are the arguments.
#[cfg(unix)]
pub(crate) fn backend_with(home: &Home, script: &str) -> (std::process::Child, Interface) {
    let programs = home.0.join("programs");
    fs::create_dir_all(&programs).unwrap();
    let git = programs.join("git");
    let folder = home.0.display();
    fs::write(&git, format!("#!/bin/sh\nPATH=${{PATH#*:}}\ncd '{folder}'\n{script}\nexec git \"$@\"\n")).unwrap();
    fs::set_permissions(&git, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", programs.display(), std::env::var("PATH").unwrap());
    start(home.command().env("PATH", path))
}

#[cfg(unix)]
fn same_details() {
    let home = Home::new("history-replaced", "");
    let project = home.repository("project");
    let file = project.join("file");
    let time = std::time::SystemTime::now() - Duration::from_secs(10);
    let write = |text| {
        fs::write(&file, text).unwrap();
        fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
    };
    write("before");
    // Git cannot use file identity or subsecond timestamps on every system.
    let (child, mut interface) =
        backend_with(&home, r#"set -- -c core.checkStat=minimal -c core.trustctime=false "$@""#);
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    write("edited");
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert_eq!(texts(&mut interface, &file), ["edited", "before"]);
    end(child, interface);
}

/// Each recording stops in the middle, until there is a file `go`. But not for ever, so that a failed test leaves nothing running.
#[cfg(unix)]
const STUCK: &str = "case \"$*\" in *project*write-tree*)
    touch started
    for i in $(seq 600); do [ -e go ] && break; sleep 0.1; done
esac";

#[cfg(unix)]
fn wait_until_stuck(home: &Home) {
    let start = Instant::now();
    while !home.0.join("started").exists() {
        assert!(start.elapsed() < PATIENCE, "nothing was recorded");
        thread::sleep(Duration::from_millis(5));
    }
}

/// If a window is killed, its Git can still be at work when the next one records.
#[cfg(unix)]
fn tried_twice() {
    let home = Home::new("history-twice", "");
    let project = home.repository("project");
    let script = "case \"$*\" in *write-tree*) [ -e failed ] || { touch failed; exit 1; } ;; esac";
    let (child, mut interface) = backend_with(&home, script);
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert!(home.0.join("failed").exists());
    end(child, interface);
}

#[cfg(unix)]
fn trust_taken_back() {
    let home = Home::new("history-trust", "");
    let project = home.repository("project");
    let state = state(&home);
    let script = STUCK.replace("esac", "[ -e failed ] || { touch failed; exit 1; } ;; esac");
    let (child, mut interface) = backend_with(&home, &script);
    open(&mut interface, &project, true, &state);
    wait_until_stuck(&home);
    let file = project.join("file");
    // This is answered after the last try.
    let question = interface.request(Request::History(HistoryRequest::Versions { path: text_of(&file), text: None }));
    open(&mut interface, &project, false, &state);
    fs::write(home.0.join("go"), "").unwrap();
    assert!(matches!(interface.answer(question), Ok(Response::Versions(versions)) if versions.is_empty()));
    assert!(home.0.join("failed").exists());
    end(child, interface);

    // What comes while it still looks for the files, or reads them, is from after the trust.
    for stuck_at in ["*--others*", "*update-index*--add*"] {
        let home = Home::new("history-trust-reading", "");
        let project = home.repository("project");
        let state = self::state(&home);
        let (child, mut interface) = backend_with(&home, &STUCK.replace("*project*write-tree*", stuck_at));
        open(&mut interface, &project, true, &state);
        wait_until_stuck(&home);
        let file = text_of(&project.join("file"));
        let question = interface.request(Request::History(HistoryRequest::Versions { path: file, text: None }));
        open(&mut interface, &project, false, &state);
        fs::write(home.0.join("go"), "").unwrap();
        let answer = interface.answer(question);
        assert!(matches!(&answer, Ok(Response::Versions(versions)) if versions.is_empty()), "{stuck_at} {answer:?}");
        end(child, interface);
    }
}

#[cfg(unix)]
fn question_after_a_save() {
    let home = Home::new("history-question", "");
    let project = home.repository("project");
    let (child, mut interface) = backend_with(&home, STUCK);
    open(&mut interface, &project, true, &state(&home));
    wait_until_stuck(&home);
    // The save and the question both come before the first recording ends.
    let file = project.join("file");
    assert_eq!(interface.save(&file, "saved", Some(stamp("a\nb\nc\n"))), saved("saved"));
    let question = interface.request(Request::History(HistoryRequest::Versions { path: text_of(&file), text: None }));
    fs::write(home.0.join("go"), "").unwrap();
    let answer = interface.answer(question);
    assert!(matches!(&answer, Ok(Response::Versions(versions)) if versions.len() == 2), "{answer:?}");
    end(child, interface);
}

#[cfg(unix)]
fn other_folder() {
    let home = Home::new("history-other-folder", "");
    let [project, other] = ["project", "other"].map(|name| home.repository(name));
    let state = state(&home);
    let (child, mut interface) = backend_with(&home, STUCK);
    open(&mut interface, &project, true, &state);
    wait_until_stuck(&home);
    // Both come after the recording that is stuck.
    let file = project.join("file");
    assert_eq!(
        interface.save(&file, "after the first recording", Some(stamp("a\nb\nc\n"))),
        saved("after the first recording")
    );
    let question = interface.request(Request::History(HistoryRequest::Versions { path: text_of(&file), text: None }));

    open(&mut interface, &other, true, &state);
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert_eq!(texts(&mut interface, &other.join("file")), ["a\nb\nc\n"]);
    assert!(!interface.is_answered(question));

    // What was under way is finished. But the user may have taken back their trust in that folder, so it is not recorded again.
    open(&mut interface, &other, false, &state);
    interface.news.clear();
    fs::write(home.0.join("go"), "").unwrap();
    let answer = interface.answer(question);
    assert!(matches!(&answer, Ok(Response::Versions(versions)) if versions.len() == 1), "{answer:?}");
    assert!(!interface.news.iter().any(is_about_history), "nobody wants to hear of that folder now");
    end(child, interface);
}

#[cfg(unix)]
fn end_of_the_backend() {
    // On a very slow machine, even this can take longer. That cannot happen every time.
    let was_quick = (0..10).any(|_| {
        let home = Home::new("history-end", "");
        let project = home.repository("project");
        let (child, mut interface) = backend_with(&home, STUCK);
        open(&mut interface, &project, true, &state(&home));
        wait_until_stuck(&home);
        interface.request(Request::History(HistoryRequest::Deleted));
        let start = Instant::now();
        end(child, interface);
        let time = start.elapsed();
        // `app` ends what Git has left running. Here nobody does.
        fs::write(home.0.join("go"), "").unwrap();
        time < Duration::from_secs(2)
    });
    assert!(was_quick);
}

/// Git keeps only the right to run a file. Nobody knows any more who else could read it, and where a link on the way leads by now.
fn put_back() {
    let home = Home::new("history-put-back", "");
    let project = home.repository("project");
    let (script, folder) = (project.join("deep/in/script"), project.join("deep/in"));
    fs::create_dir_all(&folder).unwrap();
    fs::write(&script, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    fs::remove_dir_all(project.join("deep")).unwrap();
    let [Version { at, path, .. }] = &gone(&mut interface)[..] else { panic!() };
    let mut put_back =
        || interface.ask(Request::History(HistoryRequest::PutBack { at: at.clone(), path: path.clone() }));
    assert_eq!((put_back(), fs::read(&script).unwrap()), (Ok(Response::Done), b"#!/bin/sh\n".to_vec()));
    #[cfg(unix)]
    assert_eq!(rights(&script), 0o700);

    fs::remove_dir_all(&folder).unwrap();
    fs::write(&folder, "a file where its folder was\n").unwrap();
    let answer = put_back();
    assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("the name of its folder")), "{answer:?}");
    #[cfg(unix)]
    {
        fs::remove_file(&folder).unwrap();
        std::os::unix::fs::symlink(&home.0, &folder).unwrap();
        let answer = put_back();
        assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains("the folder in is a link")), "{answer:?}");
        // Its last text can still be seen: there is no file behind the link that a save could write into.
        let answer = interface.ask(Request::History(HistoryRequest::Read { at: at.clone(), path: path.clone() }));
        assert!(matches!(&answer, Ok(Response::File { text, .. }) if text == "#!/bin/sh\n"), "{answer:?}");
        assert_eq!(crate::support::names_in(&home.0).iter().filter(|name| name.contains("script")).count(), 0);
    }
    end(child, interface);
}

fn left_out_and_cleared() {
    let home = Home::new("history-left-out", "");
    let project = home.repository("project");
    let (file, secret) = (project.join("file"), project.join("secret"));
    fs::write(&secret, "first secret").unwrap();
    // Git says the size in whole KiB, and on Windows that is none for a few short files.
    fs::write(project.join("large"), (0..20_000).map(|number| number.to_string()).collect::<String>()).unwrap();
    let state = state(&home);
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state);
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    let leave = HistoryRequest::LeaveOut { path: text_of(&secret), leave: true };
    assert_eq!(interface.ask(Request::History(leave.clone())), Ok(Response::Done));
    assert_eq!(interface.save(&secret, "second secret", Some(stamp("first secret"))), saved("second secret"));
    assert_eq!(interface.save(&file, "saved", Some(stamp("a\nb\nc\n"))), saved("saved"));
    // The past still has the secret.
    assert_eq!(texts(&mut interface, &file), ["saved", "a\nb\nc\n"]);
    assert_eq!(texts(&mut interface, &secret), ["first secret"]);
    let kept = |interface: &mut Interface| match interface.ask(Request::History(HistoryRequest::Kept)) {
        Ok(Response::Kept { bytes, left_out }) => {
            assert!(bytes > 0);
            left_out
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(kept(&mut interface), [text_of(&secret)]);

    // What cannot be left out would be recorded again, so then nothing is deleted.
    let beside = text_of(&project.with_file_name("beside"));
    let clear = |leaving_out| Request::History(HistoryRequest::Clear { leaving_out });
    let refused = interface.ask(clear(Some(beside)));
    assert!(matches!(refused, Err(Failure::Unsupported(_))), "{refused:?}");
    assert_eq!(texts(&mut interface, &file), ["saved", "a\nb\nc\n"]);

    // The next question finds the folder recorded as it is now, without what is left out.
    let other = project.join("other");
    fs::write(&other, "other secret").unwrap();
    assert_eq!(interface.ask(clear(Some(text_of(&other)))), Ok(Response::Done));
    assert_eq!(texts(&mut interface, &file), ["saved"]);
    for file in [&other, &secret] {
        let asked = HistoryRequest::Versions { path: text_of(file), text: None };
        let answer = interface.ask(Request::History(asked));
        assert!(matches!(&answer, Err(Failure::Unsupported(why)) if why.contains("left out")), "{answer:?}");
    }
    assert_eq!(kept(&mut interface), [text_of(&other), text_of(&secret)]);

    // Whoever has opened a folder without trust changes nothing of what is kept.
    open(&mut interface, &project, false, &state);
    let take_in = Request::History(HistoryRequest::LeaveOut { path: text_of(&secret), leave: false });
    for change in [take_in, clear(None)] {
        assert_eq!(interface.ask(change), Err(Failure::Untrusted));
    }
    open(&mut interface, &project, true, &state);
    assert_eq!(texts(&mut interface, &file), ["saved"]);
    assert_eq!(interface.ask(Request::History(leave)), Ok(Response::Done));
    end(child, interface);
}

/// For the local history, a file that went to the trash is a file that is gone: it is listed, shown and put back like any other.
#[cfg(target_os = "linux")]
pub fn trashed() {
    use crate::trash::{at_home, trash};
    for (name, prepare, bin) in [
        ("private", "true", ".Trash-0"),
        ("shared", "mkdir -m 1777 .Trash", ".Trash/0"),
        ("home", r#"export XDG_DATA_HOME="$1/data""#, "data/Trash"),
    ] {
        trash_inside_project(name, prepare, bin);
    }

    let home = Home::new("history-trash", "");
    let project = home.repository("project");
    let file = project.join("file");
    let (child, mut interface) = start(&mut at_home(&home));
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert_eq!(trash(&mut interface, &file), Ok(Response::Done));
    let [Version { at, path, .. }] = &gone(&mut interface)[..] else { panic!() };
    assert_eq!(*path, text_of(&file));
    let read = interface.ask(Request::History(HistoryRequest::Read { at: at.clone(), path: path.clone() }));
    assert!(matches!(&read, Ok(Response::File { text, .. }) if text == "a\nb\nc\n"), "{read:?}");

    // Its name can be taken again meanwhile. What has it now stays, until that goes to the trash too.
    let put_back = |interface: &mut Interface| {
        interface.ask(Request::History(HistoryRequest::PutBack { at: at.clone(), path: path.clone() }))
    };
    fs::write(&file, "newer\n").unwrap();
    let refused = put_back(&mut interface);
    assert!(matches!(&refused, Err(Failure::Unsupported(why)) if why.contains("has its name")), "{refused:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "newer\n");
    assert_eq!(trash(&mut interface, &file), Ok(Response::Done));
    assert_eq!(
        (put_back(&mut interface), fs::read_to_string(&file).unwrap()),
        (Ok(Response::Done), "a\nb\nc\n".into())
    );
    assert_eq!(crate::support::names_in(&home.0.join("data/Trash/files")), ["file", "file.2"]);
    end(child, interface);
}

#[cfg(target_os = "linux")]
fn trash_inside_project(name: &str, prepare: &str, bin: &str) {
    use crate::trash::{trash, with_mount};
    let home = Home::new(&format!("history-trash-{name}"), "");
    let project = home.repository("project");
    let file = project.join("file");
    let example = project.join("examples").join(bin);
    fs::create_dir_all(example.join("files")).unwrap();
    fs::create_dir_all(example.join("info")).unwrap();
    let other = example.join("files/file");
    fs::write(&other, "example").unwrap();
    let mut command = with_mount(&home, &project, r#"mount --bind "$1" "$1""#, prepare);
    let (child, mut interface) = start(home.isolate(&mut command));
    open(&mut interface, &project, true, &state(&home));
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    assert_eq!(trash(&mut interface, &file), Ok(Response::Done));
    // Record now, even if a broken recorder would never list a deletion.
    assert_eq!(interface.save(&other, "changed", Some(stamp("example"))), saved("changed"));
    assert_eq!(texts(&mut interface, &other), ["changed", "example"]);
    for name in ["files/file", "info/file.trashinfo"] {
        let copy = project.join(bin).join(name);
        assert!(copy.is_file());
        assert!(texts(&mut interface, &copy).is_empty());
    }
    let deleted = versions_of(&mut interface, HistoryRequest::Deleted);
    let [version] = &deleted[..] else { panic!("{deleted:?}") };
    assert_eq!(version.path, text_of(&file));
    end(child, interface);
}

/// Half a file under its name would look like the file. It would be gone from the list, and stand in the way of the next try.
#[cfg(unix)]
fn put_back_that_stops() {
    let home = Home::new("history-put-back-stops", "");
    let project = home.repository("project");
    let (large, state) = (project.join("large"), state(&home));
    fs::write(&large, "a".repeat(1 << 20)).unwrap();
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state);
    assert_eq!(next_state(&mut interface), ToolState::Ready);
    fs::remove_file(&large).unwrap();
    gone(&mut interface);
    end(child, interface);
    let put_back = |interface: &mut Interface| {
        let [Version { at, path, .. }] = &versions_of(interface, HistoryRequest::Deleted)[..] else { panic!() };
        interface.request(Request::History(HistoryRequest::PutBack { at: at.clone(), path: path.clone() }))
    };
    // The system lets these two write no file of more than 64 KiB. It tells the first one so, as when the disk is full, and
    // ends the second one in the middle of the file.
    for (on_a_large_file, is_told) in [("trap '' XFSZ; ", true), ("", false)] {
        let shell = format!("{on_a_large_file}ulimit -f 64; exec \"$0\" --backend");
        let (mut child, mut interface) = start(
            home.isolate(std::process::Command::new("sh").arg("-c").arg(shell).arg(std::env::current_exe().unwrap())),
        );
        open(&mut interface, &project, true, &state);
        let answer = put_back(&mut interface);
        if is_told {
            let answer = interface.answer(answer);
            assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains("too large")), "{answer:?}");
            end(child, interface);
        } else {
            assert!(!child.wait().unwrap().success());
        }
        assert_eq!(
            crate::support::names_in(&project).iter().filter(|name| name.contains("large")).count(),
            usize::from(!is_told)
        );
        assert!(!large.exists());
    }
    let (child, mut interface) = home.backend();
    open(&mut interface, &project, true, &state);
    let answer = put_back(&mut interface);
    assert_eq!((interface.answer(answer), fs::read(&large).unwrap().len()), (Ok(Response::Done), 1 << 20));
    end(child, interface);
}
