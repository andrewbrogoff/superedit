//! The box "New project": making a project from Home and from an open folder, and all that can go wrong meanwhile.
//!
//! The folder that is open has the usual fake backend. The box starts one of its own, and here that is the test.

use crate::branches::repo;
use crate::buttons::hears;
use crate::fake::Fake;
use crate::folders::{FOLDERS, TRUST, copies, open, root, row};
use crate::place::open_last;
use crate::running::post;
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use crate::title_bar::{FREE, decorate};
use futures::channel::mpsc::{self, Sender};
use gpui::{Bounds, Modifiers, Pixels, ScrollDelta, ScrollEvent, point, px, size};
use protocol::{Event, Failure, NewEnvironment, Outbox, ProjectKind, Request, Response, ToBackend, ToUi};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};
use ui::{LEAST_SIZE, Link};

const NEW: &str = "button:New project…";
pub const BOX: &str = "new project";
const CREATE: &str = "button:Create";
const TICKED: &str = "tick:Create a Git repository:true";
const ENVIRONMENT: &str = "tick:Create a virtual environment:true";
const PYTEST: &str = "tick:Add pytest (downloads it from PyPI):true";
const NEEDS: &str = "tick:Add pytest (needs the virtual environment):false";
pub const TRUSTED: &str = "trusted-folders.json";
pub const REPOSITORIES: &str = "trusted-repositories.json";
const TOOLS: &str = "environments.json";

/// The two ends that a backend has.
type Connection = (Arc<Outbox>, Sender<ToUi>);

/// The backend of the box, as far as the test plays it.
#[derive(Clone, Default)]
pub struct Maker {
    /// Whether the next backend that starts is this one. The test says so before it presses Create.
    pub is_next: Rc<Cell<bool>>,
    connection: Rc<RefCell<Option<Connection>>>,
    /// What the box has asked for, with all its backends.
    asked: Rc<RefCell<Vec<(u64, Request)>>>,
    /// How many of these the test has seen.
    seen: Cell<usize>,
}

impl Maker {
    pub fn connect(&self, fake: &Fake) -> impl Fn() -> io::Result<Link> + 'static {
        let (maker, of_folder) = (self.clone(), fake.connect());
        move || {
            if !maker.is_next.take() {
                return of_folder();
            }
            let (send, receive) = mpsc::channel(10);
            let outbox = Arc::new(Outbox::new());
            *maker.connection.borrow_mut() = Some((outbox.clone(), send));
            Ok(Link { outbox, receive })
        }
    }

    /// Takes what the box has sent by now.
    pub fn hear(&self) -> Vec<(u64, Request)> {
        const LAST: ToBackend = ToBackend::Close { path: String::new() };
        if let Some((outbox, _)) = &*self.connection.borrow() {
            outbox.push(LAST);
            while let Some(ToBackend::Request { id, body }) = outbox.next().filter(|message| *message != LAST) {
                self.asked.borrow_mut().push((id, body));
            }
        }
        self.asked.borrow().clone()
    }

    #[track_caller]
    fn is_asked(&self, screen: &mut Screen) -> (String, ProjectKind, bool, bool) {
        match self.first_request(screen) {
            Request::CreateProject { path, kind, parent, repository, .. } => (path, kind, parent, repository),
            other => panic!("{other:?}"),
        }
    }

    /// Waits for what the box asks next, unless that is to stop. Before it, threads look at the real disk and write to it.
    #[track_caller]
    pub fn first_request(&self, screen: &mut Screen) -> Request {
        let start = Instant::now();
        loop {
            if let Some((1, request)) = self.hear().split_off(self.seen.get()).pop() {
                self.seen.set(self.asked.borrow().len());
                return request;
            }
            assert!(start.elapsed().as_secs() < 60, "nothing was asked for");
            thread::sleep(Duration::from_millis(5));
            screen.cx.run_until_parked();
        }
    }

    /// Which environment the last project was to get.
    fn environment(&self) -> NewEnvironment {
        let asked = self.hear();
        let environments = asked.iter().rev().filter_map(|(_, request)| match request {
            Request::CreateProject { environment, .. } => Some(*environment),
            _ => None,
        });
        environments.into_iter().next().unwrap()
    }

    pub fn says(&self, message: ToUi, screen: &mut Screen) {
        let mut send = self.connection.borrow().as_ref().unwrap().1.clone();
        send.try_send(message).unwrap();
        screen.cx.run_until_parked();
    }

    pub fn answers(&self, result: Result<Response, Failure>, screen: &mut Screen) {
        self.says(ToUi::Response { id: 1, result }, screen);
    }

    pub fn dies(&self, screen: &mut Screen) {
        drop(self.connection.take());
        screen.cx.run_until_parked();
    }

    pub fn is_let_go(&self) -> bool {
        self.connection.borrow().as_ref().is_none_or(|(outbox, _)| outbox.is_closed())
    }
}

fn made(without_repository: Option<Failure>) -> Result<Response, Failure> {
    Ok(Response::ProjectCreated { without_repository, without_environment: None, without_pytest: None })
}

/// Home, with one folder in the list. The new project will be beside that.
pub fn home() -> (Fake, Maker, Screen, PathBuf, PathBuf) {
    let [old] = copies(["old"]);
    let state = empty_folder("new-project");
    fs::write(state.join(FOLDERS), serde_json::json!([{ "path": old }]).to_string()).unwrap();
    fs::write(state.join("window.json"), r#"{"is_closed":true}"#).unwrap();
    let (fake, maker) = (Fake::with_files(&[]), Maker::default());
    let mut screen = Screen::empty(maker.connect(&fake), &state);
    let workspace = screen.workspace.clone();
    screen.cx.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.open_last_folder(window, cx)));
    screen.wait_until_sees(&row(&old).replace("choice:", "chosen:"), true);
    (fake, maker, screen, old.parent().unwrap().into(), state)
}

/// Opens the box from Home and fills it in.
fn fill(screen: &mut Screen, kind: &str, name: &str) {
    screen.click(NEW).click(&format!("button:{kind}")).type_text(name);
}

fn create(maker: &Maker, screen: &mut Screen) {
    maker.is_next.set(true);
    screen.click(CREATE);
}

#[track_caller]
pub fn says(screen: &mut Screen, text: &str) {
    screen.wait_until_sees(&format!("new project news:{text}"), true);
}

/// The kinds that look chosen.
fn marked(screen: &mut Screen) -> Vec<&'static str> {
    let kinds = ["Empty", "Python", "JavaScript", "Rust"];
    let places = kinds.map(|kind| (kind, screen.cx.debug_bounds(format!("button:{kind}").leak()).unwrap()));
    let (quads, scale) = screen.cx.update(|window, _| (window.painted_quads(), window.scale_factor()));
    let is_marked = |place: Bounds<Pixels>| {
        quads.iter().any(|quad| quad.bounds == place.scale(scale) && !quad.background.is_transparent())
    };
    places.into_iter().filter(|(_, place)| is_marked(*place)).map(|(kind, _)| kind).collect()
}

#[test]
fn a_project_is_made_with_the_keyboard_alone_and_opens_with_its_main_file_in_front() {
    let (fake, maker, mut screen, around, _) = home();
    screen.press("shift-tab shift-tab").press_button();
    assert!(screen.sees(BOX));
    screen.press("escape");
    assert!(!screen.sees(BOX));
    screen.press_button(); // The keyboard is back on it.
    assert!(screen.sees(BOX));
    assert_eq!(screen.pressed(), ["Empty", "Create a Git repository"]);
    assert!(screen.sees("new project says:Give the project a name."));
    let what = |screen: &mut Screen, role: &str, key: &str| -> Vec<String> {
        hears(screen, role).iter().map(|aria| aria[key].as_str().unwrap_or_default().to_owned()).collect()
    };
    assert_eq!(what(&mut screen, "Dialog", "label"), ["New project"]);
    assert_eq!(what(&mut screen, "CheckBox", "label"), ["Create a Git repository"]);
    assert_eq!(what(&mut screen, "Status", "label").last().unwrap(), "Give the project a name.");
    let names = what(&mut screen, "Button", "label");
    assert!(names.contains(&format!("In {}. Choose another folder", around.display())), "{names:?}");

    // The keyboard is in the field for the name. Before that are the kinds, and behind it the button for the place and the tick.
    screen.press("shift-tab").press_button();
    screen.press("shift-tab shift-tab").press_button();
    let all =
        ["Python", "Create a Git repository", "Create a virtual environment", "Add pytest (downloads it from PyPI)"];
    assert_eq!(screen.pressed(), all);
    screen.press("tab tab tab tab tab").press_button().press_button();
    assert_eq!(screen.pressed(), all);
    assert_eq!(marked(&mut screen), ["Python"]);
    screen.press("shift-tab shift-tab").type_text(" my shop ");
    let path = around.join("my shop");
    assert!(screen.sees(&format!("new project says:It will be in {}", path.display())));
    maker.is_next.set(true);
    screen.press("enter");
    let asked = maker.is_asked(&mut screen);
    assert_eq!(asked, (path.to_str().unwrap().into(), ProjectKind::Python, false, true));
    let news = format!("Making {}…", path.display());
    assert!(screen.sees(&format!("new project news:{news}")));
    assert!(what(&mut screen, "Status", "label").contains(&news));

    fs::create_dir(&path).unwrap();
    fs::write(path.join("main.py"), "").unwrap();
    fake.state().disk.insert(path.join("main.py").to_str().unwrap().into(), "print()\n".into());
    maker.answers(made(None), &mut screen);
    screen.wait_until_sees("folder:my shop", true);
    assert!(maker.is_let_go() && !screen.sees(BOX));
    assert!(screen.sees(TRUST), "nobody trusts a new project without being asked");
    screen.click("button:Trust");
    let start = Instant::now();
    while !screen.sees("front:main.py") {
        assert!(start.elapsed().as_secs() < 60);
        fake.work(screen.wait(500));
    }
    screen.shows("print()\n").press("x").shows("xprint()\n");
    assert!(!screen.sees("button:Dismiss"));
}

#[test]
fn a_new_project_from_an_open_folder_asks_what_closing_that_asks() {
    let [old] = copies(["old"]);
    let maker = Maker::default();
    let fake = Fake::with_files(&[]);
    let state = empty_folder("new-project");
    let mut screen = Screen::open(maker.connect(&fake), &state, old.to_str().unwrap());
    screen.click("button:Trust").press("shift-escape alt-insert").type_text("unsaved");
    let path = old.with_file_name("new");
    let make = |screen: &mut Screen| {
        screen.press("alt-shift-o").type_text("new project").press("enter").type_text("new");
        create(&maker, screen);
        assert_eq!(maker.is_asked(screen).0, path.to_str().unwrap());
        fs::create_dir(&path).unwrap();
        maker.answers(made(Some(Failure::Unsupported("Git is not installed".into()))), screen);
        assert!(screen.sees("button:Discard") && !screen.sees(BOX));
    };
    make(&mut screen);
    screen.click("button:Cancel");
    let news =
        format!("notice:The new project is in {}. It has no Git repository: Git is not installed", path.display());
    assert!(screen.sees("folder:old") && screen.sees(&news));
    screen.shows("unsaved");

    fs::remove_dir(&path).unwrap();
    make(&mut screen);
    screen.click("button:Discard");
    screen.workspace = root(&mut screen);
    screen.wait_until_sees("folder:new", true);
    assert!(screen.sees(TRUST) && screen.sees(&news));
}

/// Git looks only at its start whether it would replace a file. The place beside the open folder can be in the same working copy.
#[test]
fn nothing_is_made_while_git_changes_the_files() {
    for (begin, begin_more, doing) in [("ctrl-~", "down down enter", "switching the branch"), ("ctrl-t", "", "pulling")]
    {
        let [old] = copies(["old"]);
        let (fake, maker) = (Fake::with_files(&[]), Maker::default());
        fake.state().repo = Some(repo());
        let mut screen = Screen::open(maker.connect(&fake), &empty_folder("new-project"), old.to_str().unwrap());
        screen.click("button:Trust");
        fake.settle(&mut screen);
        screen.press(begin);
        fake.settle(&mut screen);
        fake.state().git_waits = true;
        screen.press(begin_more).press("alt-shift-o down enter").type_text("shop");
        create(&maker, &mut screen);
        says(&mut screen, &format!("Nothing was made, because Git is still {doing}."));
        assert!(maker.is_next.get());
    }
}

/// Another program can ask for a file at any time.
#[test]
fn a_file_that_opens_meanwhile_leaves_the_keyboard_in_the_box() {
    let [old] = copies(["old"]);
    let (_fake, mut screen, state) = open(&old, &[]);
    screen.press("alt-shift-o down enter").wait(5000);
    screen.cx.update(|window, _| window.activate_window());
    post(&state, serde_json::json!({ "path": old.join("other") }).to_string().as_bytes(), &mut screen);
    screen.type_text("shop");
    let news = format!("notice:You were typing. Opening {} in the background.", old.join("other").display());
    assert!(screen.sees("Name:shop") && screen.sees(&news));
}

/// A question that is open when the project is done is about something else, and so is its answer.
#[test]
fn a_project_that_is_done_while_the_window_asks_something_changes_nothing() {
    for answer in ["button:Cancel", "button:Discard"] {
        let [old] = copies(["old"]);
        let (fake, maker) = (Fake::with_files(&[]), Maker::default());
        let mut screen = Screen::open(maker.connect(&fake), &empty_folder("new-project"), old.to_str().unwrap());
        screen.click("button:Trust").press("shift-escape alt-insert").type_text("unsaved");
        screen.press("alt-shift-o").type_text("new project").press("enter").type_text("new");
        create(&maker, &mut screen);
        let (path, ..) = maker.is_asked(&mut screen);
        fs::create_dir(&path).unwrap();
        assert!(!screen.cx.simulate_close());
        maker.answers(made(None), &mut screen);
        screen.click(answer);
        if answer == "button:Discard" {
            assert!(!screen.is_open());
            continue;
        }
        assert!(screen.sees("folder:old") && screen.sees(&format!("notice:The new project is in {path}.")));
        screen.press("end").type_text("!").shows("unsaved!");
    }
}

/// The answers are about another folder, which was at this path once.
#[test]
fn what_was_answered_about_an_earlier_folder_is_forgotten_before_anything_is_made() {
    let (_fake, maker, mut screen, around, state) = home();
    let place = |name: &str| around.join(name).to_str().unwrap().to_owned();
    let gone = [place("shop"), place("shop/part"), place("SHOP"), place("Shop/Deep/er")];
    let kept = [place("shop2"), place("sho"), around.to_str().unwrap().into()];
    let all = |value: serde_json::Value| -> serde_json::Value {
        gone.iter().chain(&kept).map(|path| (path.clone(), value.clone())).collect::<serde_json::Map<_, _>>().into()
    };
    fs::write(state.join(TRUSTED), all(true.into()).to_string()).unwrap();
    fs::write(state.join(TOOLS), all(serde_json::json!({ "Python": "evil" })).to_string()).unwrap();
    fill(&mut screen, "Rust", "Shop");
    #[cfg(unix)]
    {
        // They are kept by the real path.
        let link = state.join("link");
        std::os::unix::fs::symlink(&around, &link).unwrap();
        screen.click("button:Choose…").cx.simulate_path_prompt_response(|_| Some(vec![link]));
        screen.cx.run_until_parked();
    }
    create(&maker, &mut screen);
    assert_eq!(maker.is_asked(&mut screen).0, place("Shop"));
    for file in [TRUSTED, TOOLS] {
        let left: BTreeMap<String, serde_json::Value> =
            serde_json::from_slice(&fs::read(state.join(file)).unwrap()).unwrap();
        assert!(left.len() == kept.len() && kept.iter().all(|path| left.contains_key(path)), "{file}: {left:?}");
    }
}

/// Such as in another window, which still asked about the earlier folder. Also if only a part of the project could be made.
#[test]
fn the_new_folder_asks_about_trust_whatever_was_answered_meanwhile() {
    for answer in [made(None), Err(Failure::Failed("no room".into()))] {
        let (_fake, maker, mut screen, _, state) = home();
        fill(&mut screen, "Empty", "shop");
        create(&maker, &mut screen);
        let (path, ..) = maker.is_asked(&mut screen);
        fs::create_dir(&path).unwrap();
        // The earlier one had a repository too, and the user trusted all its worktrees.
        let git = Path::new(&path).join(".git");
        fs::write(state.join(TRUSTED), serde_json::json!({ path: true }).to_string()).unwrap();
        fs::create_dir(&git).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(state.join(REPOSITORIES), serde_json::json!({ git.to_str().unwrap(): true }).to_string()).unwrap();
        // The disk still says so when the folder is there.
        let lock = fs::File::create(state.join(format!("{REPOSITORIES}.lock"))).unwrap();
        lock.lock().unwrap();
        maker.answers(answer.clone(), &mut screen);
        if answer.is_err() {
            screen.wait_until_sees("button:Open it", true);
            screen.click("button:Open it");
        }
        screen.wait_until_sees("folder:shop", true);
        assert!(screen.sees(TRUST));
        lock.unlock().unwrap();
        wait_for_file(&state.join(TRUSTED), "{}"); // For the next start, and for agents.
        wait_for_file(&state.join(REPOSITORIES), "{}");
    }
}

#[test]
fn nothing_is_made_if_an_earlier_answer_cannot_be_forgotten() {
    for file in [TRUSTED, TOOLS] {
        let (_fake, maker, mut screen, around, state) = home();
        fs::create_dir(state.join(file)).unwrap();
        fill(&mut screen, "Empty", "shop");
        create(&maker, &mut screen);
        screen.wait_until_sees("button:Cancel", true); // It is gone meanwhile.
        let said = hears(&mut screen, "Alert").pop().unwrap()["label"].as_str().unwrap().to_owned();
        // The reason is in the words of the system.
        let words = format!("because the answers about an earlier folder {}", around.join("shop").display());
        assert!(said.starts_with("Nothing was made, ") && said.contains(&words), "{file}: {said}");
        assert!(maker.hear().is_empty() && maker.is_next.get(), "a backend was started");
    }
}

#[test]
fn what_is_there_already_is_neither_replaced_nor_forgotten() {
    let (fake, maker, mut screen, around, state) = home();
    let folder = around.join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(around.join("file"), "").unwrap();
    let trusted = serde_json::json!({ folder.to_str().unwrap(): true }).to_string();
    fs::write(state.join(TRUSTED), &trusted).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("nowhere", around.join("link")).unwrap();
    screen.click(NEW);
    for name in ["file", if cfg!(unix) { "link" } else { "file" }, "folder"] {
        screen.press("ctrl-a").type_text(name);
        create(&maker, &mut screen);
        let is = if name == "folder" { "a folder" } else { "something else at" };
        says(&mut screen, &format!("There is {is} {} already.", around.join(name).display()));
        assert_eq!(screen.sees("button:Open it"), name == "folder", "{name}");
    }
    #[cfg(target_os = "linux")]
    {
        let (long, screen) = ("a".repeat(300), &mut screen);
        screen.press("ctrl-a").type_text(&long);
        create(&maker, screen);
        says(screen, &format!("{} cannot be used: File name too long (os error 36)", around.join(long).display()));
        screen.press("ctrl-a").type_text("folder");
        create(&maker, screen);
    }
    assert!(maker.hear().is_empty() && fs::read_to_string(state.join(TRUSTED)).unwrap() == trusted);
    // What is said goes with the name that it is about.
    screen.type_text("s");
    assert!(!screen.sees("button:Open it"));
    screen.press("backspace enter");
    screen.wait_until_sees("button:Open it", true);
    maker.is_next.set(false);
    screen.click("button:Open it");
    screen.wait_until_sees("folder:folder", true);
    assert!(!screen.sees(BOX) && !screen.sees(TRUST) && fake.state().starts == 1);
}

#[test]
fn a_name_that_is_none_says_so_and_create_leads_to_the_field() {
    let (_fake, maker, mut screen, around, _) = home();
    screen.click(NEW);
    for name in ["a/b", "..", "/shop", " . "] {
        screen.press("ctrl-a").type_text(name);
        maker.is_next.set(true);
        screen.press("enter").press("tab tab tab tab").press_button();
        assert!(screen.sees("new project says:This name cannot be used: choose a name, not a path."), "{name}");
        let said = hears(&mut screen, "Status").pop().unwrap()["label"].as_str().unwrap().to_owned();
        assert!(said.starts_with("This name cannot be used"), "{name}: {said}");
        assert!(maker.is_next.get(), "{name}");
        // The keyboard is back in the field.
    }
    // A pasted line ending would hide a part of the name.
    screen.cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("one\ntwo\n".into())));
    screen.press("ctrl-a ctrl-v");
    assert!(screen.sees(&format!("new project says:It will be in {}", around.join("onetwo").display())));
}

#[test]
fn the_box_keeps_the_keyboard_and_the_mouse_until_it_closes() {
    let (_fake, _maker, mut screen, _, _) = home();
    screen.click(NEW);
    // Four kinds, the field, the place, the tick, Cancel and Create.
    for key in ["tab", "shift-tab"] {
        for step in 1..=9 {
            screen.press(key);
            screen.type_text("x");
            let has_field = screen.sees("Name:x");
            assert_eq!(has_field, step == 9, "{key} {step}");
        }
        screen.press("backspace");
        assert!(screen.sees("Name:"));
    }
    screen.press("alt-shift-o ctrl-e alt-insert ctrl-f4").type_text("still here");
    assert!(screen.sees("Name:still here") && screen.sees(BOX));
    let behind = screen.cx.debug_bounds("button:Open…").unwrap().center();
    screen.cx.simulate_click(behind, Modifiers::none());
    assert!(!screen.cx.did_prompt_for_paths() && screen.sees(BOX));
    let title = screen.cx.debug_bounds(BOX).unwrap().origin + point(px(6.0), px(6.0));
    screen.cx.simulate_click(title, Modifiers::none());
    screen.type_text("!");
    assert!(screen.sees("Name:still here!"));
    screen.press("escape");
    assert!(!screen.sees(BOX));
    screen.type_text("o");
    // Home has the keyboard.
    assert!(screen.fields().iter().any(|[_, name, text]| name == "Open a folder" && text == "o"));
}

#[test]
fn the_user_can_choose_where_the_project_goes() {
    let (_fake, maker, mut screen, around, _) = home();
    let other = around.join("other");
    fs::create_dir(&other).unwrap();
    fill(&mut screen, "JavaScript", "shop");
    screen.click("button:Choose…");
    screen.cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        None
    });
    screen.cx.run_until_parked();
    assert!(screen.sees(&format!("around:{}", around.display())));
    screen.click("button:Choose…").click(TICKED);
    screen.cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
    screen.cx.run_until_parked();
    assert!(screen.sees(&format!("new project says:It will be in {}", other.join("shop").display())));
    // It goes away before the user is done. It is not made again: its disk may only be missing for now.
    fs::remove_dir(&other).unwrap();
    create(&maker, &mut screen);
    says(&mut screen, &format!("{} cannot be used: it is not there any more", other.display()));
    fs::create_dir(&other).unwrap();
    screen.click(CREATE);
    let path = other.join("shop").to_str().unwrap().to_owned();
    assert_eq!(maker.is_asked(&mut screen), (path, ProjectKind::JavaScript, false, false));
}

/// Without any folder in the list. The tests must not make that folder in the home of whoever runs them, so they only look at the request.
#[test]
fn the_first_project_goes_to_a_folder_for_projects() {
    let (fake, maker, state) = (Fake::with_files(&[]), Maker::default(), empty_folder("new-project"));
    drop(open_last(&fake, &state));
    let mut screen = Screen::empty(maker.connect(&fake), &state);
    let workspace = screen.workspace.clone();
    screen.cx.update(|window, cx| workspace.update(cx, |workspace, cx| workspace.open_last_folder(window, cx)));
    let projects = env::home_dir().unwrap().join("Projects");
    let name = format!("superedit-test-{}", std::process::id());
    fill(&mut screen, "Empty", &name);
    assert!(screen.sees(&format!("new project says:It will be in {}", projects.join(&name).display())));
    create(&maker, &mut screen);
    let (path, _, parent, _) = maker.is_asked(&mut screen);
    assert!(path.ends_with(&name) && parent != projects.is_dir(), "{path} {parent}");
}

#[test]
fn a_second_create_and_escape_do_nothing_while_the_project_is_made() {
    let (_fake, maker, mut screen, around, _) = home();
    fill(&mut screen, "Python", "shop");
    maker.is_next.set(true);
    screen.click("button:Choose…").click_twice_at_once(CREATE);
    maker.is_asked(&mut screen);
    maker.is_next.set(true);
    screen.press("enter escape").click(CREATE).press("escape");
    assert!(maker.is_next.get() && maker.hear().len() == 1 && screen.sees(BOX) && !maker.is_let_go());
    // The form stays as it was when Create was pressed.
    screen.cx.simulate_path_prompt_response(|_| Some(vec![around.join("old")]));
    screen.type_text("next").press("backspace ctrl-z").click("button:Rust").click(TICKED).click("button:Choose…");
    assert!(screen.sees("Name:shop") && screen.sees(TICKED) && !screen.cx.did_prompt_for_paths());
    assert!(screen.sees(&format!("around:{}", around.display())) && screen.pressed()[0] == "Python");
    let mut parts = ["TextInput", "CheckBox", "Button"].map(|role| hears(&mut screen, role)).concat();
    parts.retain(|aria| aria["description"] == "Unavailable while the project is being made");
    assert_eq!(parts.len(), 10, "the field, three ticks, four kinds, the place and Create: {parts:?}");
    // A button that only flickers could get a click that was meant for another one.
    assert!(!screen.sees("button:Stop") && !screen.sees("button:Cancel"));
    maker.answers(Err(Failure::Failed("no room".into())), &mut screen);
    says(&mut screen, "The project was not made: no room");
    assert!(maker.is_let_go() && screen.sees("button:Cancel"));
    screen.type_text("s").press("enter");
    let (path, kind, ..) = maker.is_asked(&mut screen);
    assert!(path.ends_with("shops") && kind == ProjectKind::Python, "all that was filled in is still there");
}

#[test]
fn a_slow_project_can_be_stopped_and_then_left() {
    let (_fake, maker, mut screen, around, _) = home();
    fill(&mut screen, "Python", "shop");
    create(&maker, &mut screen);
    maker.is_asked(&mut screen);
    screen.wait(1000).click_twice_at_once("button:Stop");
    assert_eq!(maker.hear().last(), Some(&(2, Request::StopGit)));
    assert!(screen.sees("new project news:Stopping Git…") && !maker.is_let_go());
    screen.wait(999).click("button:Stop");
    assert!(!maker.is_let_go() && maker.hear().len() == 2, "only a second decision gives up");
    screen.wait(1).click("button:Stop waiting");
    let path = around.join("shop");
    says(&mut screen, &format!("Nobody knows how much of the project was made. Look at {} first.", path.display()));
    assert!(maker.is_let_go());
    screen.press("escape");
    assert!(!screen.sees(BOX));

    // The window can close at any moment. Its backend ends with it.
    fill(&mut screen, "Python", "shop");
    screen.click(TICKED);
    create(&maker, &mut screen);
    maker.is_asked(&mut screen);
    screen.wait(1000).click("button:Stop");
    assert!(screen.sees("new project news:Stopping…"), "no Git was asked for");
    assert!(screen.cx.simulate_close());
    screen.kill();
    assert!(maker.is_let_go());
}

/// The disk with the state folder can be the slow one.
#[test]
fn a_project_that_waits_for_its_turn_is_given_up_at_once() {
    let (_fake, maker, mut screen, _, state) = home();
    let lock = fs::File::create(state.join(format!("{TRUSTED}.lock"))).unwrap();
    lock.lock().unwrap();
    fill(&mut screen, "Python", "shop");
    create(&maker, &mut screen);
    screen.wait(1000).click("button:Stop");
    says(&mut screen, "Nothing was made.");
    lock.unlock().unwrap();
    wait_for_file(&state.join(TRUSTED), "{}");
    screen.wait(1000);
    assert!(maker.is_next.get(), "the project was made all the same");
}

#[test]
fn a_backend_that_dies_or_does_not_start_is_not_asked_again() {
    let (fake, maker, mut screen, around, _) = home();
    fill(&mut screen, "Rust", "shop");
    create(&maker, &mut screen);
    let (path, ..) = maker.is_asked(&mut screen);
    maker.dies(&mut screen);
    says(&mut screen, "The project was not made: the backend ended meanwhile");
    assert!(!screen.sees("button:Open it"));
    create(&maker, &mut screen);
    maker.is_asked(&mut screen);
    fs::create_dir(around.join("shop")).unwrap();
    maker.dies(&mut screen);
    says(&mut screen, &format!("The project in {path} is not complete: the backend ended meanwhile"));
    assert!(maker.hear().len() == 2 && screen.sees("button:Open it"));

    screen.press("ctrl-a").type_text("other");
    fake.state().cannot_start = true;
    screen.click(CREATE);
    says(&mut screen, "Nothing was made, because the backend cannot be started: no such program");
}

#[test]
fn in_small_windows_the_buttons_stay_in_sight_and_the_rest_follows_the_keyboard() {
    let (_fake, maker, mut screen, around, _) = home();
    let name = "long name ".repeat(20);
    screen.click(NEW).click("button:Python").click(ENVIRONMENT).type_text(&name);
    let alone = ENVIRONMENT.replace("true", "false");
    let says_plan = format!("new project says:It will be in {}", around.join(name.trim()).display());
    decorate(&mut screen, FREE); // Then the window has a row for its own buttons above the box.
    for size in [LEAST_SIZE, size(px(420.0), px(600.0)), size(px(640.0), px(400.0))] {
        screen.cx.simulate_resize(size);
        let window = gpui::Bounds { origin: point(px(0.0), px(0.0)), size };
        let is_inside = |screen: &mut Screen, name: &str| {
            let place = screen.cx.debug_bounds(name.to_owned().leak()).unwrap();
            place == place.intersect(&window)
        };
        for name in [BOX, CREATE, "button:Cancel"] {
            assert!(is_inside(&mut screen, name), "{name} at {size:?}");
        }
        let of_box = screen.cx.debug_bounds(BOX).unwrap();
        let path = screen.cx.debug_bounds(says_plan.clone().leak()).unwrap();
        assert!(path.right() < of_box.right() && path.size.height > px(50.0), "all of the path at {size:?}: {path:?}");
        let below = screen.cx.debug_bounds(CREATE).unwrap().top();
        let above = of_box.top();
        // From the field: the place, the ticks, Cancel, Create, and the kinds again.
        let stops = [
            "button:Choose…",
            TICKED,
            &alone,
            NEEDS,
            CREATE,
            CREATE,
            "button:Empty",
            "button:Python",
            "button:JavaScript",
        ];
        for name in stops.into_iter().chain(["button:Rust", "Name:"]) {
            screen.press("tab");
            if name != "Name:" {
                let place = screen.cx.debug_bounds(name.to_owned().leak()).unwrap();
                let is_in_sight = name == CREATE || place.top() >= above && place.bottom() <= below;
                assert!(is_in_sight, "{name} at {size:?}: {place:?}");
            }
        }
    }
    // The mouse can look at the rest too, while the keyboard stays on the first line.
    screen.cx.simulate_resize(LEAST_SIZE);
    screen.press("shift-tab");
    let (before, position) = (screen.cx.debug_bounds(TICKED).unwrap(), screen.place("button:Choose…").unwrap());
    let delta = ScrollDelta::Pixels(point(px(0.0), px(-40.0)));
    screen.cx.simulate_event(ScrollEvent { position, delta, ..Default::default() });
    screen.cx.run_until_parked();
    assert_eq!(screen.cx.debug_bounds(TICKED).unwrap().top(), before.top() - px(40.0));
    screen.press("tab");
    // What is done and what goes wrong is said at the end, and must be seen at once.
    screen.press("ctrl-a").type_text("shop");
    create(&maker, &mut screen);
    maker.is_asked(&mut screen);
    maker.says(ToUi::Event(Event::AddingPytest), &mut screen);
    let is_in_sight = |screen: &mut Screen, news: &'static str| {
        screen.wait_until_sees(news, true);
        let (news, button) = (screen.cx.debug_bounds(news).unwrap(), screen.cx.debug_bounds("button:Stop"));
        let button = button.or_else(|| screen.cx.debug_bounds(CREATE)).unwrap();
        assert!(news.bottom() <= button.top(), "{news:?} {button:?}");
    };
    is_in_sight(&mut screen, "new project news:Downloading pytest…");
    maker.answers(Err(Failure::Failed("no room".into())), &mut screen);
    is_in_sight(&mut screen, "new project news:The project was not made: no room");
}

/// Whoever goes to another folder and then begins a project would otherwise lose the box.
#[test]
fn a_folder_that_was_chosen_before_does_not_open_behind_the_box() {
    let [folder] = copies(["folder"]);
    let state = empty_folder("new-project");
    fs::write(state.join(FOLDERS), serde_json::json!([{ "path": folder }]).to_string()).unwrap();
    fs::write(state.join("window.json"), r#"{"is_closed":true}"#).unwrap();
    let fake = Fake::with_files(&[]);
    let mut screen = open_last(&fake, &state);
    screen.wait_until_sees(&row(&folder).replace("choice:", "chosen:"), true);
    screen.press_and_click("enter", NEW);
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(5)); // The window would wait for its files, which another thread writes.
        screen.wait(20);
    }
    assert!(screen.sees(BOX) && fake.state().starts == 0);
}

#[test]
fn the_line_in_the_list_opens_the_box_beside_the_open_folder() {
    let [old] = copies(["old"]);
    let (_fake, mut screen, _) = open(&old, &[]);
    screen.press("alt-shift-o");
    let lines = ["chosen:Open folder…:", "choice:New project…:", "choice:Close project:"];
    let heights = lines.map(|line| screen.place(line).unwrap().y);
    assert!(heights.is_sorted(), "{heights:?}");
    screen.press("down");
    assert!(screen.sees("news:Makes a folder with the first files of a project, and opens it."));
    screen.press("enter").type_text("new");
    let path: &Path = &old.with_file_name("new");
    assert!(screen.sees(&format!("new project says:It will be in {}", path.display())) && !screen.sees("picker"));
    screen.press("escape");
    assert!(!screen.sees(BOX) && screen.sees("folder:old"));
    screen.check_keyboard();
}

#[test]
fn a_python_project_gets_an_environment_which_is_chosen_before_it_opens() {
    let (_fake, maker, mut screen, around, state) = home();
    fill(&mut screen, "Python", "shop");
    create(&maker, &mut screen);
    let (path, ..) = maker.is_asked(&mut screen);
    assert_eq!(maker.environment(), NewEnvironment::WithPytest);
    for (event, news) in
        [(Event::MakingEnvironment, "Creating the environment…"), (Event::AddingPytest, "Downloading pytest…")]
    {
        maker.says(ToUi::Event(event), &mut screen);
        assert!(screen.sees(&format!("new project news:{news}")));
        assert!(hears(&mut screen, "Status").iter().any(|aria| aria["label"] == news));
    }
    screen.wait(1000).click("button:Stop");
    assert!(screen.sees("new project news:Stopping…"), "Git is done");
    fs::create_dir(&path).unwrap();
    let why = Some(Failure::Failed("It was stopped. Try again.".into()));
    let answer =
        Response::ProjectCreated { without_repository: None, without_environment: None, without_pytest: why.clone() };
    maker.answers(Ok(answer), &mut screen);
    screen.wait_until_sees("folder:shop", true);
    let place = format!("notice:The new project is in {path}.");
    assert!(screen.sees(&format!("{place} pytest is not installed. It was stopped. Try again.")));
    let tools = fs::read_to_string(state.join(TOOLS)).unwrap();
    let chosen = around.join("shop").join(".venv");
    assert_eq!(tools, serde_json::json!({ &path: { "Python": chosen } }).to_string());

    // Without an environment there is nothing to choose.
    let (_fake, maker, mut screen, _, state) = home();
    fill(&mut screen, "Python", "shop");
    create(&maker, &mut screen);
    let (path, ..) = maker.is_asked(&mut screen);
    fs::create_dir(&path).unwrap();
    let git = Some(Failure::Failed("Git was stopped".into()));
    let answer = Response::ProjectCreated { without_repository: git, without_environment: why, without_pytest: None };
    maker.answers(Ok(answer), &mut screen);
    screen.wait_until_sees("folder:shop", true);
    let environment = "It has no virtual environment. It was stopped. Try again.";
    let git = "It has no Git repository: Git was stopped";
    assert!(screen.sees(&format!("notice:The new project is in {path}. {environment} {git}")));
    assert_eq!(fs::read_to_string(state.join(TOOLS)).unwrap(), "{}");
}

/// The file can be damaged by then, or its disk full.
#[test]
fn an_environment_that_cannot_be_kept_as_chosen_is_said() {
    let (_fake, maker, mut screen, _, state) = home();
    fill(&mut screen, "Python", "shop");
    create(&maker, &mut screen);
    let (path, ..) = maker.is_asked(&mut screen);
    fs::create_dir(&path).unwrap();
    fs::remove_file(state.join(TOOLS)).unwrap();
    fs::create_dir(state.join(TOOLS)).unwrap();
    maker.answers(made(None), &mut screen);
    screen.wait_until_sees("folder:shop", true);
    let why = fs::read(state.join(TOOLS)).unwrap_err();
    let news = format!("Choose .venv in the bar on top yourself, because that could not be kept: {why}.");
    assert!(screen.sees(&format!("notice:The new project is in {path}. {news}")));
}

#[test]
fn pytest_needs_the_environment_and_only_python_has_either() {
    let (_fake, maker, mut screen, _, _) = home();
    let (no_environment, no_pytest) = (ENVIRONMENT.replace("true", "false"), PYTEST.replace("true", "false"));
    let asks_for = |screen: &mut Screen, wanted| {
        create(&maker, screen);
        maker.is_asked(screen);
        assert_eq!(maker.environment(), wanted);
        maker.answers(Err(Failure::Failed("no room".into())), screen);
        screen.wait_until_sees("button:Cancel", true);
    };
    screen.click(NEW);
    assert!(!screen.sees(ENVIRONMENT) && !screen.sees(PYTEST));
    screen.type_text("shop").click("button:Python");
    assert!(screen.sees(ENVIRONMENT) && screen.sees(PYTEST));
    screen.click(PYTEST);
    assert!(screen.sees(&no_pytest));
    asks_for(&mut screen, NewEnvironment::Empty);
    screen.click(&no_pytest).click(ENVIRONMENT);
    assert!(screen.sees(&no_environment) && screen.sees(NEEDS));
    let heard = hears(&mut screen, "CheckBox").pop().unwrap();
    assert_eq!(heard["label"], "Add pytest (needs the virtual environment)");
    screen.click(NEEDS);
    assert!(screen.sees(NEEDS), "it is not possible alone");
    asks_for(&mut screen, NewEnvironment::No);
    // What was ticked before counts again.
    screen.click(&no_environment);
    assert!(screen.sees(PYTEST));
    screen.click("button:Rust");
    assert!(!screen.sees(ENVIRONMENT) && !screen.sees(PYTEST));
    asks_for(&mut screen, NewEnvironment::No);
}
