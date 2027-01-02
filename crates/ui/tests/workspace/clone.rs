//! The box "Clone a repository". What it has in common with "New project" is tested there.

use crate::buttons::hears;
use crate::fake::{self, Fake, Repo};
use crate::folders::{TRUST, copies, root};
use crate::new_project::{BOX, Maker, TRUSTED, home, says};
use crate::screen::{Screen, empty_folder};
use crate::state_files::wait_for_file;
use gpui::{ClipboardItem, Modifiers, px, size};
use protocol::{ChangeKind, Event, Failure, FileStatus, Request, Response, ToUi};
use std::fs;
use std::path::Path;
use ui::LEAST_SIZE;

const OPEN: &str = "button:Clone…";
const CLONE: &str = "button:Clone";
const ADDRESS: &str = "https://example.com/ann/shop.git";

fn paste(screen: &mut Screen, text: &str) {
    screen.cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
    screen.press("ctrl-a ctrl-v");
}

#[track_caller]
fn click_in<'a>(screen: &'a mut Screen, field: &str) -> &'a mut Screen {
    let place = screen.cx.debug_bounds(field.to_owned().leak()).unwrap().center();
    screen.cx.simulate_click(place, Modifiers::none());
    screen
}

/// What is asked for after a click on "Clone": the address, the path, and the clone that only has to be moved.
#[track_caller]
fn clone(maker: &Maker, screen: &mut Screen) -> (String, String, Option<String>) {
    maker.is_next.set(true);
    screen.click(CLONE);
    asked(maker, screen)
}

#[track_caller]
fn asked(maker: &Maker, screen: &mut Screen) -> (String, String, Option<String>) {
    match maker.first_request(screen) {
        Request::Clone { address, path, parent: false, finished } => (address, path, finished),
        other => panic!("{other:?}"),
    }
}

fn cloned(folder: &Path, elsewhere: Option<&str>, remarks: &str) -> Result<Response, Failure> {
    let elsewhere = elsewhere.map(|why| Failure::Failed(why.into()));
    Ok(Response::Cloned { folder: folder.to_str().unwrap().into(), elsewhere, remarks: remarks.into() })
}

fn step(step: &str, percent: u8) -> ToUi {
    ToUi::Event(Event::Cloning { step: step.into(), percent })
}

#[track_caller]
fn plan(screen: &mut Screen, text: &str) {
    assert!(screen.sees(&format!("new project says:{text}")), "{:?}", hears(screen, "Status"));
}

#[test]
fn a_repository_is_cloned_with_the_keyboard_alone_and_opens_with_the_question_about_trust() {
    let (_fake, maker, mut screen, around, state) = home();
    let path = around.join("shop");
    fs::write(state.join(TRUSTED), serde_json::json!({ path.to_str().unwrap(): true }).to_string()).unwrap();
    screen.press("shift-tab").press_button();
    assert!(screen.sees(BOX) && hears(&mut screen, "Dialog")[0]["label"] == "Clone a repository");
    assert!(hears(&mut screen, "CheckBox").is_empty() && !screen.sees("button:Python"));
    plan(&mut screen, "Paste the address of a repository.");
    paste(&mut screen, &format!("  {ADDRESS}\n"));
    plan(&mut screen, &format!("It will be in {}", path.display()));
    assert!(screen.sees("Name:shop"));
    maker.is_next.set(true);
    screen.press("enter");
    let place = path.to_str().unwrap().to_owned();
    assert_eq!(asked(&maker, &mut screen), (ADDRESS.into(), place, None));
    wait_for_file(&state.join(TRUSTED), "{}"); // That was about an earlier folder.
    assert!(screen.sees(&format!("new project news:Cloning into {}…", path.display())));
    let mut fields = hears(&mut screen, "TextInput");
    fields.retain(|aria| aria["description"] == "Unavailable while the repository is being cloned");
    assert_eq!(fields.len(), 2);
    screen.type_text("x").press("escape");
    assert!(screen.sees(&format!("Address:  {ADDRESS}")) && screen.sees(BOX));

    for percent in [7, 45] {
        maker.says(step("Receiving objects", percent), &mut screen);
        assert!(screen.sees(&format!("new project news:Receiving objects: {percent}%")));
        // A screen reader would say each percentage.
        assert!(hears(&mut screen, "Status").iter().any(|aria| aria["label"] == "Receiving objects"));
    }
    fs::create_dir(&path).unwrap();
    maker.answers(cloned(&path, None, ""), &mut screen);
    screen.wait_until_sees("folder:shop", true);
    assert!(maker.is_let_go() && !screen.sees(BOX) && screen.sees(TRUST) && !screen.sees("button:Dismiss"));
}

#[test]
fn the_name_goes_with_the_address_until_the_user_changes_it() {
    let (_fake, maker, mut screen, around, _) = home();
    screen.click(OPEN).type_text("git@example.com:ann/shop");
    assert!(screen.sees("Name:shop"));
    screen.type_text("2");
    assert!(screen.sees("Name:shop2"));
    // The address, the button for the place, and the name.
    screen.press("tab tab").type_text("x");
    assert!(screen.sees("Name:shop2x"));
    screen.press("shift-tab shift-tab").type_text("3");
    assert!(screen.sees("Name:shop2x") && screen.sees("Address:git@example.com:ann/shop23"));
    // Whoever empties it wants another one.
    screen.press("tab tab ctrl-a backspace");
    plan(&mut screen, "Give the folder a name.");
    maker.is_next.set(true);
    screen.press("enter").type_text("y");
    assert!(screen.sees("Name:y") && maker.is_next.get());
    screen.press("backspace shift-tab shift-tab").type_text("4");
    assert!(screen.sees("Name:shop234"));
    plan(&mut screen, &format!("It will be in {}", around.join("shop234").display()));
    // A name of the user's own stays, also if the address has the same one for a moment.
    screen.press("tab tab").type_text("5").press("shift-tab shift-tab").type_text("56");
    assert!(screen.sees("Name:shop2345") && screen.sees("Address:git@example.com:ann/shop23456"));
    // And also if they go back to one that it had from the address.
    screen.press("tab tab backspace shift-tab shift-tab").type_text("7");
    assert!(screen.sees("Name:shop234") && screen.sees("Address:git@example.com:ann/shop234567"));
}

/// The sentence comes from the same check as in the backend.
#[test]
fn a_wrong_address_says_so_and_nothing_is_started() {
    let (_fake, maker, mut screen, _, _) = home();
    screen.click(OPEN);
    maker.is_next.set(true);
    for address in ["ext::sh -c x", "/home/ann/shop", "https://ann:secret@example.com/shop"] {
        paste(&mut screen, address);
        let why = protocol::clone_address(address).unwrap_err();
        plan(&mut screen, why);
        // From another part of the box, it leads to the field that is wrong.
        screen.press("tab").click(CLONE).type_text("!");
        assert!(screen.sees("Address:!") || screen.sees(&format!("Address:{address}!")), "{address}");
        assert!(maker.is_next.get(), "{address}");
    }
}

#[test]
fn a_clone_that_fails_or_is_stopped_can_be_tried_again() {
    let (_fake, maker, mut screen, around, _) = home();
    screen.click(OPEN).type_text(ADDRESS);
    clone(&maker, &mut screen);
    maker.says(step("Receiving objects", 45), &mut screen);
    screen.wait(1000).click("button:Stop");
    assert!(maker.hear().last() == Some(&(2, Request::StopGit)) && screen.sees("new project news:Stopping Git…"));
    maker.answers(Err(Failure::Failed("Git was stopped.".into())), &mut screen);
    says(&mut screen, "The repository was not cloned.\nGit was stopped.");
    assert!(maker.is_let_go() && screen.sees(&format!("Address:{ADDRESS}")) && screen.sees("Name:shop"));
    screen.press("end").type_text("x"); // The keyboard is where it was.
    assert!(!screen.sees("new project news:The repository was not cloned.\nGit was stopped."));

    // Nobody is left to tidy up.
    let left = format!(
        "A part of it may be left beside {}, in a folder whose name begins with .superedit-clone.",
        around.join("shop.gitx").display()
    );
    clone(&maker, &mut screen);
    maker.dies(&mut screen);
    says(&mut screen, &format!("The repository was not cloned: the backend ended meanwhile. {left}"));
    clone(&maker, &mut screen);
    screen.wait(1000).click("button:Stop").wait(1000).click("button:Stop waiting");
    says(&mut screen, &left);
}

/// Something else has the name by now. Nobody wants to wait for the same download twice.
#[test]
fn a_clone_without_its_name_is_only_moved_by_the_next_try() {
    let (_fake, maker, mut screen, around, _) = home();
    let private = around.join(".superedit-clone-1");
    fs::create_dir(&private).unwrap();
    let place = |name: &str| around.join(name).to_str().unwrap().to_owned();
    let whole = Some(private.to_str().unwrap().to_owned());
    screen.click(OPEN).type_text(ADDRESS);
    assert_eq!(clone(&maker, &mut screen).2, None);
    maker.answers(cloned(&private, Some("it is taken"), "It is empty."), &mut screen);
    let news = format!(
        "The clone is whole, but it is still in {}, because it cannot be moved: it is taken. Choose another name or \
         place, and it is moved there without another download. It is empty.",
        private.display()
    );
    says(&mut screen, &news);
    // What is in the way is seen before the backend is asked, and the clone is not forgotten for that.
    fs::create_dir(place("shop")).unwrap();
    maker.is_next.set(true);
    screen.click(CLONE);
    says(&mut screen, &format!("There is a folder {} already.", place("shop")));
    click_in(&mut screen, "Name:shop").press("end").type_text("2");
    assert_eq!(clone(&maker, &mut screen), (ADDRESS.into(), place("shop2"), whole.clone()));
    maker.answers(cloned(&private, Some("it is taken"), ""), &mut screen);
    screen.wait_until_sees("button:Open it", true);

    // Another address is another repository.
    click_in(&mut screen, &format!("Address:{ADDRESS}")).press("end").type_text("x");
    assert_eq!(clone(&maker, &mut screen).2, None);
    maker.answers(Err(Failure::Failed("no".into())), &mut screen);
    screen.wait_until_sees("button:Cancel", true);
    screen.press("backspace");
    assert_eq!(clone(&maker, &mut screen).2, None);
    maker.answers(cloned(&private, Some("it is taken"), ""), &mut screen);
    screen.wait_until_sees("button:Open it", true);
    screen.click("button:Open it");
    screen.wait_until_sees("folder:.superedit-clone-1", true);
    assert!(screen.sees(TRUST));
}

#[test]
fn closing_the_window_asks_while_a_repository_is_cloned() {
    let question = "question:A repository is still being cloned";
    let (_fake, maker, mut screen, around, _) = home();
    screen.click(OPEN).type_text(ADDRESS);
    assert!(screen.cx.simulate_close(), "nothing is lost yet");
    clone(&maker, &mut screen);
    assert!(!screen.cx.simulate_close() && screen.sees(question));
    screen.click("button:Keep the window open");
    assert!(screen.sees(BOX) && !maker.is_let_go());

    // What is done while the question is open must not put another one under the next key.
    assert!(!screen.cx.simulate_close());
    fs::create_dir(around.join("shop")).unwrap();
    maker.answers(cloned(&around.join("shop"), None, "It is empty."), &mut screen);
    screen.wait(500);
    assert!(screen.sees(question) && !screen.sees(TRUST));
    screen.click("button:Keep the window open");
    assert!(screen.sees(&format!("notice:The clone is in {}. It is empty.", around.join("shop").display())));

    screen.click(OPEN).type_text("git@example.com:other");
    clone(&maker, &mut screen);
    assert!(!screen.cx.simulate_close());
    screen.click("button:Close");
    assert!(!screen.is_open());
    screen.kill();
    assert!(maker.is_let_go());
}

#[test]
fn a_clone_from_an_open_folder_opens_after_its_questions() {
    let [old] = copies(["old"]);
    let (fake, maker) = (Fake::with_files(&[]), Maker::default());
    let mut screen = Screen::open(maker.connect(&fake), &empty_folder("clone"), old.to_str().unwrap());
    screen.click("button:Trust").press("shift-escape alt-insert").type_text("unsaved");
    screen.press("alt-shift-o").type_text("clone…"); // Without the dots, it could be in the path of this repository.
    assert!(screen.sees("news:Copies a repository from a server into a new folder, and opens it."));
    screen.press("enter").type_text(ADDRESS);
    clone(&maker, &mut screen);
    let path = old.with_file_name("shop");
    fs::create_dir(&path).unwrap();
    maker.answers(cloned(&path, None, "It is empty."), &mut screen);
    screen.click("button:Discard");
    screen.workspace = root(&mut screen);
    screen.wait_until_sees("folder:shop", true);
    assert!(screen.sees(TRUST) && screen.sees(&format!("notice:The clone is in {}. It is empty.", path.display())));
}

#[test]
fn closing_during_a_commit_and_a_clone_names_both() {
    let (fake, maker) = (Fake::with_files(&[("a", "a")]), Maker::default());
    let files = vec![FileStatus { path: fake::path("a"), staged: Some(ChangeKind::Modified), unstaged: None }];
    fake.state().repo = Some(Repo { files, ..Repo::default() });
    let mut screen = Screen::open(maker.connect(&fake), &empty_folder("clone"), fake::FOLDER);
    screen.click("button:Trust");
    fake.settle(&mut screen);
    screen.press("ctrl-k").type_text("message").press("ctrl-enter");
    screen.press("alt-shift-o").type_text("clone…").press("enter").type_text(ADDRESS);
    clone(&maker, &mut screen);
    assert!(!screen.cx.simulate_close() && screen.sees("question:A commit is still running"));
    let detail = "If the window closes now, Git and its hooks are stopped, and there may be no commit. The repository that is \
                  being cloned is removed too.";
    assert!(screen.sees(&format!("detail:{detail}")));
}

#[test]
fn in_small_windows_the_form_and_its_buttons_can_be_reached() {
    let (_fake, maker, mut screen, _, _) = home();
    for size in [size(px(420.0), px(600.0)), size(px(640.0), px(400.0)), LEAST_SIZE] {
        screen.cx.simulate_resize(size);
        let right = |screen: &mut Screen, name: &str| screen.cx.debug_bounds(name.to_owned().leak()).unwrap().right();
        assert!(right(&mut screen, OPEN) < size.width, "{size:?}");
        screen.click(OPEN).type_text(ADDRESS);
        for name in ["Address:https://example.com/ann/shop.git", "button:Choose…", "Name:shop", CLONE] {
            assert!(right(&mut screen, name) < right(&mut screen, BOX), "{name} at {size:?}");
        }
        clone(&maker, &mut screen);
        maker.answers(Err(Failure::Failed("no such repository\n".repeat(30))), &mut screen);
        screen.wait_until_sees("button:Cancel", true);
        let bottom = screen.cx.debug_bounds(CLONE).unwrap().bottom();
        assert!(bottom < size.height, "{size:?}");
        screen.click("button:Cancel");
    }
}
