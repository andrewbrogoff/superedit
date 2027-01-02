//! What all buttons have in common: a shortcut to learn, a name to hear, and the keyboard.

use crate::fake::{FOLDER, Fake};
use crate::screen::{Screen, empty_folder};
use gpui::{Decorations, Modifiers, MouseButton, OperatingSystem, Tiling, VisualContext};
use protocol::{Event, ToolState};

const FREE: Decorations =
    Decorations::Client { tiling: Tiling { top: false, left: false, right: false, bottom: false } };

/// What a screen reader is told about everything of this kind.
pub fn hears(screen: &mut Screen, role: &str) -> Vec<serde_json::Value> {
    screen.cx.simulate_accessibility_activation();
    let nodes = screen.cx.update(|window, _| window.debug_a11y_tree_json()).unwrap();
    let nodes: serde_json::Value = serde_json::from_str(&nodes).unwrap();
    let nodes = nodes["nodes"].as_object().unwrap().values().map(|node| node["aria"].clone());
    nodes.filter(|aria| aria["role"] == role).collect()
}

/// Opens two files in a window that has to draw its own title bar.
fn open_two(os: OperatingSystem) -> (Fake, Screen) {
    let fake = Fake::with_files(&[("a", "a"), ("b", "b")]);
    let mut screen = Screen::on(os, fake.connect(), &empty_folder("buttons"));
    screen.open_folder(FOLDER);
    screen.click("button:Do not trust");
    fake.work(&mut screen);
    for name in ["tree:a", "tree:b"] {
        screen.double_click(name);
        fake.work(&mut screen);
    }
    let window = screen.cx.window_handle();
    screen.cx.simulate_window_decorations_change(window, FREE);
    screen.cx.run_until_parked();
    (fake, screen)
}

#[test]
fn a_sign_says_its_name_and_its_shortcut_when_the_mouse_rests_on_it() {
    for (os, key) in
        [(OperatingSystem::Linux, "Ctrl+F4"), (OperatingSystem::Windows, "Ctrl+F4"), (OperatingSystem::Mac, "Cmd+W")]
    {
        let (_, mut screen) = open_two(os);
        for (button, tooltip) in
            [("close:a", format!("tooltip:Close ({key})")), ("window:Minimise", "tooltip:Minimise".into())]
        {
            let place = screen.place(button).unwrap();
            screen.cx.simulate_mouse_move(place, None, Modifiers::none());
            screen.wait(400);
            assert!(!screen.sees(&tooltip), "a mouse that only passes by shows nothing");
            screen.wait(200);
            assert!(screen.sees(&tooltip), "{tooltip} on {os:?}");
        }
    }
}

#[test]
fn a_screen_reader_hears_the_name_of_every_button() {
    let (_, mut screen) = open_two(OperatingSystem::Linux);
    let buttons = hears(&mut screen, "Button");
    let mut names: Vec<_> = buttons.iter().map(|aria| aria["label"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "All commands",
            "Changes",
            "Close",
            "Close",
            "Close",
            "Debug",
            "Debug panel",
            "Files",
            "History",
            "Maximise or restore",
            "Minimise",
            "Mode: System",
            "New file",
            "Open another folder, or close this one",
            "Problems",
            "Program: Choose a program",
            "Run",
            "Search",
            "Soft wrap in files without an ending: Off",
            "Stop",
            "Terminal",
            "Tests",
            "Theme: Slate",
            "Trust…"
        ],
        "the window and two tabs can be closed"
    );
}

/// The icon looks different while the panel is open, which not everybody sees.
#[test]
fn a_screen_reader_hears_whether_the_panel_is_open() {
    let (_, mut screen) = open_two(OperatingSystem::Linux);
    for is_open in ["True", "False"] {
        let button = hears(&mut screen, "Button").into_iter().find(|aria| aria["label"] == "Files").unwrap();
        assert_eq!(button["toggled"], is_open);
        screen.press("alt-1 alt-1");
    }
    for is_open in ["False", "True"] {
        let button = hears(&mut screen, "Button").into_iter().find(|aria| aria["label"] == "Tests").unwrap();
        assert_eq!(button["toggled"], is_open);
        screen.press("alt-4");
    }
}

#[test]
fn the_sign_that_closes_a_tab_works_with_the_mouse_and_with_the_keyboard() {
    let (_, mut screen) = open_two(OperatingSystem::Linux);
    screen.click("close:a").type_text("!").shows("!b");
    assert!(!screen.sees("tab:a") && screen.sees("tab:b"));
    let (_, mut screen) = open_two(OperatingSystem::Linux);
    screen.press("alt-1 tab").press_button().type_text("!").shows("!b");
    assert!(!screen.sees("tab:a") && screen.sees("tab:b"));
}

#[test]
fn a_button_that_the_mouse_presses_leaves_the_keyboard_in_the_document() {
    let (_, mut screen) = open_two(OperatingSystem::Linux);
    let place = screen.place("window:Maximise or restore").unwrap();
    screen.cx.simulate_mouse_down(place, MouseButton::Left, Modifiers::none());
    screen.type_text("!").shows("!b");
}

/// The line of the button moves down when another one appears above it.
#[test]
fn a_button_keeps_the_keyboard_when_the_window_changes_around_it() {
    let fake = Fake::with_files(&[("a", "a")]);
    let mut screen = Screen::open(fake.connect(), &empty_folder("buttons"), FOLDER);
    screen.click("button:Do not trust").press("tab");
    let state = ToolState::Missing { hint: "install it".into() };
    fake.say(Event::Tool { name: "ty".into(), state }, &mut screen);
    assert!(screen.sees("notice:ty: install it"));
    screen.press_button();
    assert!(screen.sees("button:Do not trust"));
}
