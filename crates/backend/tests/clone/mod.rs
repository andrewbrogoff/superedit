//! Cloning into a new folder: it gets its name only when it is whole, nothing that others have is touched, and nothing of a half one stays.
//! A script stands for SSH, so no test uses the network or a key.

use crate::git::Home;
use crate::support::{Interface, names_in, text_of};
use crate::{end, start};
use protocol::{Event, Failure, Request, Response};
use std::fs;
use std::path::Path;
use std::process::Child;

pub const TESTS: &[(&str, fn())] = &[
    ("a_clone_gets_its_name_when_it_is_whole", whole),
    ("a_clone_that_fails_leaves_nothing_behind", failing),
    ("an_address_that_is_refused_never_reaches_git", refused),
    ("a_clone_whose_place_is_taken_stays_and_can_be_moved_without_git", taken_meanwhile),
    ("a_clone_that_is_stopped_leaves_nothing_behind", stopped),
];

#[cfg(unix)]
pub const ONLY_ON_UNIX: &[(&str, fn())] = &[("a_folder_that_takes_the_place_of_the_clone_is_left_alone", swapped)];

/// Runs on this computer what would run on the server.
const SERVE: &str = "echo >> \"$HOME/called\"; for last; do :; done\neval \"$last\"";

/// A server with one repository, and a backend whose SSH is this script.
fn server(name: &str, ssh: &str) -> (Home, Child, Interface) {
    let home = Home::new(name, "");
    let shop = home.repository("server/shop");
    fs::write(shop.join(".gitmodules"), "").unwrap();
    home.git(&shop, &["add", "."]);
    home.git(&shop, &["commit", "--quiet", "--message=second"]);
    fs::write(home.0.join("ssh"), ssh).unwrap();
    let (child, interface) =
        start(home.command().env("GIT_SSH_COMMAND", "sh \"$HOME/ssh\"").env("GIT_SSH_VARIANT", "ssh"));
    (home, child, interface)
}

fn request(home: &Home, path: &Path) -> Request {
    let address = format!("me@example.invalid:{}", text_of(&home.0.join("server/shop")).replace('\\', "/"));
    Request::Clone { address, path: text_of(path), parent: false, finished: None }
}

const SUBMODULES: &str =
    "Its submodules are not here yet. To get them, run “git submodule update --init” in the terminal.";

fn cloned(folder: &Path, remarks: &str) -> Result<Response, Failure> {
    Ok(Response::Cloned { folder: text_of(folder), elsewhere: None, remarks: remarks.into() })
}

fn whole() {
    let (home, child, mut interface) = server("clone-whole", SERVE);
    // No folder is open, and nobody has said that they trust one.
    let folder = home.0.join("Projects/Größe 1");
    let mut wanted = request(&home, &folder);
    let Request::Clone { parent, .. } = &mut wanted else { unreachable!() };
    *parent = true;
    assert_eq!(interface.ask(wanted), cloned(&folder, SUBMODULES));
    assert_eq!(names_in(&home.0.join("Projects")), ["Größe 1"]);
    assert_eq!(home.output(&folder, &["status", "--porcelain=v2", "--branch"]).lines().count(), 4);
    assert_eq!(fs::read(folder.join("file")).unwrap(), b"a\nb\nc\n");
    end(child, interface);
}

fn failing() {
    let (home, child, mut interface) = server("clone-failing", "echo 'Host key verification failed.' >&2; exit 255");
    let before = names_in(&home.0);
    let why = interface.ask(request(&home, &home.0.join("shop")));
    assert!(matches!(&why, Err(Failure::Failed(why)) if why.starts_with("SSH does not know this server")), "{why:?}");
    assert_eq!(names_in(&home.0), before);
    let missing = interface.ask(request(&home, &home.0.join("missing/shop")));
    assert!(matches!(missing, Err(Failure::Failed(_))), "{missing:?}");
    end(child, interface);

    let (child, mut interface) = start(home.command().env("PATH", "/nowhere"));
    let why = interface.ask(request(&home, &home.0.join("shop")));
    assert!(matches!(&why, Err(Failure::Unsupported(why)) if why.contains("git-scm.com")), "{why:?}");
    assert_eq!(names_in(&home.0), before);
    end(child, interface);
}

fn refused() {
    let (home, child, mut interface) = server("clone-refused", SERVE);
    let before = names_in(&home.0);
    let clone = |address: &str, name: &str| {
        let path = text_of(&home.0) + std::path::MAIN_SEPARATOR_STR + name;
        Request::Clone { address: address.into(), path, parent: false, finished: None }
    };
    let Request::Clone { address, .. } = request(&home, &home.0) else { unreachable!() };
    for (address, name) in
        [("https://me:secret@example.invalid/shop", "shop"), ("server/shop", "shop"), (&address, "..")]
    {
        let answer = interface.ask(clone(address, name));
        assert!(matches!(&answer, Err(Failure::Failed(why)) if !why.contains("secret")), "{answer:?}");
    }
    assert!(interface.news.is_empty(), "{:?}", interface.news);
    assert_eq!(names_in(&home.0), before);
    end(child, interface);
}

fn taken_meanwhile() {
    // An empty folder stays one too.
    let (home, child, mut interface) = server("clone-taken-empty", &format!("mkdir \"$HOME/shop\"\n{SERVE}"));
    let answer = interface.ask(request(&home, &home.0.join("shop")));
    assert!(matches!(&answer, Ok(Response::Cloned { elsewhere: Some(_), .. })), "{answer:?}");
    assert_eq!(names_in(&home.0.join("shop")), [""; 0]);
    end(child, interface);

    // Another program is faster, such as the user's own Git in a terminal.
    let (home, child, mut interface) =
        server("clone-taken", &format!("mkdir \"$HOME/shop\"; echo mine > \"$HOME/shop/mine\"\n{SERVE}"));
    let (taken, other) = (home.0.join("shop"), home.0.join("other"));
    let Ok(Response::Cloned { folder, elsewhere: Some(_), remarks }) = interface.ask(request(&home, &taken)) else {
        panic!("it took the place of something")
    };
    assert_eq!(names_in(&taken), ["mine"]);
    assert!(Path::new(&folder).join("file").is_file() && remarks == SUBMODULES);

    let again = |path: &Path| {
        let Request::Clone { address, path, parent, .. } = request(&home, path) else { unreachable!() };
        Request::Clone { address, path, parent, finished: Some(folder.clone()) }
    };
    let answer = interface.ask(again(&taken));
    assert!(matches!(&answer, Ok(Response::Cloned { folder: still, elsewhere: Some(_), .. }) if *still == folder));
    assert_eq!(interface.ask(again(&other)), cloned(&other, ""));
    assert!(other.join(".git").is_dir() && !Path::new(&folder).exists());
    let answer = interface.ask(again(&home.0.join("third")));
    assert!(matches!(&answer, Err(Failure::Failed(why)) if why.ends_with("is not there any more.")), "{answer:?}");
    assert_eq!(fs::read(home.0.join("called")).unwrap().len(), 1, "it was cloned again");
    end(child, interface);
}

const HANG: &str = "printf 'Receiving objects:  45%% (9/20)\\r' >&2; sleep 60";

fn stopped() {
    for backend_ends in [false, true] {
        let (home, mut child, mut interface) = server(&format!("clone-stopped-{backend_ends}"), HANG);
        let before = names_in(&home.0);
        // It is too early, and must not reach what comes later.
        assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
        let clone = interface.request(request(&home, &home.0.join("shop")));
        interface.wait_for(|event| matches!(event, Event::Cloning { percent: 45, .. }));
        assert_eq!(names_in(&home.0).len(), before.len() + 1);
        if backend_ends {
            interface.close();
            assert!(child.wait().unwrap().success());
        } else {
            for _ in 0..2 {
                assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
            }
            assert_eq!(interface.answer(clone), Err(Failure::Failed("Git was stopped.".into())));
            end(child, interface);
        }
        assert_eq!(names_in(&home.0), before);
    }
}

/// What others put there may be worth something, and a link could lead anywhere.
#[cfg(unix)]
fn swapped() {
    let swap = "cd \"$HOME\"; private=$(echo .superedit-clone-*); mv \"$private\" moved; mkdir \"$private\"; touch \"$private/theirs\"";
    let (home, child, mut interface) = server("clone-swapped", &format!("{swap}; {HANG}"));
    let theirs = |home: &Home| {
        let names = names_in(&home.0);
        let private = names.iter().find(|name| name.starts_with(".superedit-clone-")).expect("it was removed");
        assert_eq!(names_in(&home.0.join(private)), ["theirs"]);
        assert!(!home.0.join("shop").exists());
    };
    // A Git that ends by itself would empty the folder that it finds there.
    let clone = interface.request(request(&home, &home.0.join("shop")));
    interface.wait_for(|event| matches!(event, Event::Cloning { .. }));
    assert_eq!(interface.ask(Request::StopGit), Ok(Response::Done));
    assert!(interface.answer(clone).is_err());
    theirs(&home);
    end(child, interface);

    // This hook of the user runs when all is there.
    let (home, child, mut interface) = server("clone-swapped-late", SERVE);
    let hook = home.0.join("hooks/post-checkout");
    fs::create_dir(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\n{swap}\n")).unwrap();
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    home.git(&home.0, &["config", "--global", "core.hooksPath", &text_of(hook.parent().unwrap())]);
    let answer = interface.ask(request(&home, &home.0.join("shop")));
    assert!(matches!(&answer, Err(Failure::Failed(why)) if why.contains("another program")), "{answer:?}");
    theirs(&home);
    end(child, interface);
}
