//! The tools of a language in the open folder: which Python environment, Rust toolchain or Zig it uses, and choosing another one.
//!
//! The bar on top names what the language of the document in front uses. The backend finds that out and lists what else there is,
//! because only it starts programs. A choice is told to it at once, and again with every `OpenFolder`, so a new backend knows it too.
//! It is kept in the state folder, by folder and language, and never in the project.

use crate::backend::Asked;
use crate::button::sign_button;
use crate::document::explain;
use crate::font::with_keycaps;
use crate::go_to::Purpose;
use crate::highlight::Language;
use crate::icon::{WARNING, icon};
use crate::keys::ChooseTools;
use crate::picker::Row;
use crate::state_file;
use crate::theme::theme;
use crate::workspace::Workspace;
use gpui::{Context, Div, Stateful, Window, div, prelude::*, px};
use protocol::{Failure, Offer, Request, Response};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

const FILE: &str = "environments.json";

/// What the file holds: for each folder, what the user chose for each language.
type Kept = BTreeMap<String, BTreeMap<String, String>>;

/// The languages whose tools can be chosen, each with the names of the files and folders in which a project says what it wants.
const LANGUAGES: [(Language, &str, &[&str]); 3] = [
    (Language::Python, "Python", &[".venv", "pyvenv.cfg", "python", "python.exe"]),
    (Language::Rust, "Rust", &["rust-toolchain", "rust-toolchain.toml"]),
    (Language::Zig, "Zig", &[]),
];

const UNTRUSTED: &str = "Tools are neither looked for nor started until you trust this folder.";

#[derive(Default)]
pub(crate) struct Environments {
    /// What the user chose for the open folder, by language.
    pub chosen: BTreeMap<String, String>,
    /// What the backend said last, by language. It is forgotten when the folder is told to a backend, which finds everything again.
    pub found: BTreeMap<&'static str, Found>,
    /// What each line of the open box chooses.
    offered: Vec<Option<String>>,
}

#[derive(Default)]
pub(crate) struct Found {
    /// The number of the newest request. The answer to an older one may not know the newest choice.
    asked: u64,
    /// What the bar shows, or why nothing can be used. `None` until the first answer.
    used: Option<Result<String, String>>,
    offers: Vec<Offer>,
}

fn keep(state_dir: &Path, folder: String, language: &str, choice: Option<String>) -> io::Result<()> {
    state_file::change(state_dir, FILE, |kept: &mut Kept| {
        let of_folder = kept.entry(folder).or_default();
        match choice {
            Some(choice) => of_folder.insert(language.into(), choice),
            None => of_folder.remove(language),
        };
        kept.retain(|_, of_folder| !of_folder.is_empty());
    })
}

/// Forgets the choices for a folder and all folders in it, because a new one takes their place.
pub(crate) fn forget(state_dir: &Path, folder: &str) -> io::Result<()> {
    state_file::forget_folder::<BTreeMap<String, String>>(state_dir, FILE, folder)
}

/// The choices for this folder, shared by the window and agents.
pub fn chosen_environments(state_dir: &Path, folder: &str) -> io::Result<BTreeMap<String, String>> {
    Ok(state_file::read::<Kept>(state_dir, FILE)?.remove(folder).unwrap_or_default())
}

/// Knowing the tools.
impl Workspace {
    /// Takes over what the user chose for the folder that is being opened.
    pub(crate) fn recall_environments(&mut self, cx: &mut Context<Self>) {
        let kept = chosen_environments(&self.state_dir, &self.tree.root);
        if let Err(error) = &kept {
            // The next choice writes a damaged file anew, so this is the word about that.
            let file = self.state_dir.join(FILE);
            let found = "Until you choose again, the tools of each folder are found automatically";
            self.tell(format!("{} cannot be used: {error}. {found}", file.display()), cx);
        }
        let chosen = kept.unwrap_or_default();
        self.environments = Environments { chosen, ..Environments::default() };
    }

    /// Why the Python that the user chose cannot be used, if the newest answer about it says so. Nothing may start with it then,
    /// and the backend cannot ask the program before each start, which would hold up Stop. It is asked again here, because a
    /// Python that was only slow to answer once must not be refused for ever.
    pub(crate) fn unusable_python(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let found = self.environments.found.get("Python")?;
        let is_newest =
            self.environments.chosen.contains_key("Python") && !self.backend.asked.contains_key(&found.asked);
        let reason = found.used.clone().filter(|_| is_newest)?.err()?;
        self.ask_environment("Python", cx);
        Some(reason)
    }

    /// The language of the document in front, if its tools can be chosen.
    fn tools_language(&self, cx: &Context<Self>) -> Option<&'static str> {
        let language = Language::of(&self.front_path(cx)?)?;
        LANGUAGES.iter().find(|(known, ..)| *known == language).map(|(_, name, _)| *name)
    }

    /// Asks what the language of the document in front uses, unless that is known. This is called before each drawing.
    pub(crate) fn note_environment(&mut self, cx: &mut Context<Self>) {
        let unknown = |language: &&str| !self.environments.found.contains_key(language);
        if let Some(language) = self.tools_language(cx).filter(unknown) {
            self.ask_environment(language, cx);
        }
    }

    fn ask_environment(&mut self, language: &'static str, cx: &mut Context<Self>) {
        if self.trusted != Some(true) {
            return;
        }
        let request = Request::Environment { language: language.into() };
        if let Some(id) = self.ask(request, Asked::Environment, cx) {
            self.environments.found.entry(language).or_default().asked = id;
        }
    }

    pub(crate) fn environment_came(
        &mut self,
        id: u64,
        result: Result<Response, Failure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if result == Err(Failure::Stale) {
            // A newer search ended this one. If its language is in front, the next drawing asks again.
            self.environments.found.retain(|_, found| found.asked != id);
            return cx.notify();
        }
        let Some(found) = self.environments.found.values_mut().find(|found| found.asked == id) else { return };
        let (used, offers) = match result {
            Ok(Response::Environment { used, offers }) => (used, offers),
            other => (Err(other.err().map_or(String::new(), explain)), Vec::new()),
        };
        (found.used, found.offers) = (Some(used), offers);
        self.show_offers(window, cx);
        cx.notify();
    }

    /// A project says in a few files which tools it wants. If one of them is new, changed or gone, or the program that the user
    /// chose, what was found can be out of date.
    pub(crate) fn environment_file_changed(&mut self, path: &str, cx: &mut Context<Self>) {
        let name = Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let folder = Path::new(&self.tree.root);
        let is_chosen = |language: &str| {
            let chosen = self.environments.chosen.get(language);
            chosen.is_some_and(|choice| protocol::chosen_path(choice, folder) == Path::new(path))
        };
        let concerns = |(_, language, files): &&(Language, &str, &[&str])| files.contains(&name) || is_chosen(language);
        let Some((_, language, _)) = LANGUAGES.iter().find(concerns) else { return };
        if self.tools_language(cx) == Some(language) {
            self.ask_environment(language, cx); // What the bar shows stays until the answer is there.
        } else {
            self.environments.found.remove(language);
        }
    }
}

/// Choosing.
impl Workspace {
    pub(crate) fn choose_tools(&mut self, _: &ChooseTools, window: &mut Window, cx: &mut Context<Self>) {
        let Some(language) = self.tools_language(cx) else { return };
        // rustup finds the toolchain for Cargo and for a shell. See `for_terminal` in the backend.
        let only_server = "A part of a name. Tests and the terminal do not follow this choice";
        let hint = if language == "Rust" { only_server } else { "A part of a name, or a path" };
        self.open_picker(Purpose::Tools(language), "Choose the tools", hint.into(), window, cx);
        self.ask_environment(language, cx);
        self.show_offers(window, cx);
    }

    /// Whether the first answer about a language is still to come.
    fn is_looking(&self, language: &str) -> bool {
        let is_known = self.environments.found.get(language).is_some_and(|found| found.used.is_some());
        self.trusted == Some(true) && !is_known
    }

    /// Shows what fits the text of the field, if the box for tools is open.
    pub(crate) fn show_offers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, Purpose::Tools(language))) =
            self.picking.as_ref().map(|open| (open.view.clone(), open.purpose))
        else {
            return;
        };
        let typed = view.read(cx).text(cx).trim().to_owned();
        let is_trusted = self.trusted == Some(true);
        // An answer from before a new choice is shown until the next one is there.
        let found = self.environments.found.get(language).filter(|found| is_trusted && found.used.is_some());
        let known = found.map_or(&[][..], |found| &found.offers);
        // A whole path means that path, so what is said about a line, which has its path, is not searched.
        let fits = |offer: &&Offer| {
            let has = |text: &String| text.to_lowercase().contains(&typed.to_lowercase());
            has(&offer.name) || has(&offer.detail) || offer.choice.as_ref() == Some(&typed)
        };
        let mut offers: Vec<Offer> = known.iter().filter(fits).cloned().collect();
        offers.sort_by_key(|offer| offer.name != typed); // The exact name before those that only have it in them.
        if found.is_some() && !typed.is_empty() && !known.iter().any(|offer| offer.choice.as_ref() == Some(&typed)) {
            let about = "Enter takes what you typed: a path, also one from the open folder or with ~, or a name \
                         that the tools of the language know.";
            offers.push(Offer {
                choice: Some(typed.clone()),
                name: typed,
                detail: "typed".into(),
                about: about.into(),
            });
        }
        let news = match found {
            None if !is_trusted => Some(UNTRUSTED.into()),
            None => Some("Looking…".into()),
            Some(_) => None,
        };
        self.environments.offered = offers.iter().map(|offer| offer.choice.clone()).collect();
        // The choice is marked here, because it counts before the backend has answered.
        let chosen = self.environments.chosen.get(language);
        let mark = |offer: &Offer| if offer.choice.as_ref() == chosen { " · current" } else { "" };
        // Two with the same name say where they are.
        let is_alone = |offer: &Offer| known.iter().filter(|other| other.name == offer.name).count() < 2;
        let rows = offers.into_iter().map(|offer| Row {
            key: offer.choice.clone().unwrap_or_default(),
            detail: format!("{}{}", offer.detail, mark(&offer)).trim_start_matches(" · ").into(),
            label: offer.choice.clone().filter(|_| !is_alone(&offer)).unwrap_or(offer.name),
            about: offer.about,
            ..Row::default()
        });
        let more_come = self.is_looking(language);
        if view.update(cx, |view, cx| view.show(rows.collect(), news, more_come, cx)) {
            self.take_offer(language, window, cx); // Enter was pressed before the lines were there.
        }
    }

    /// Takes the chosen line of the box.
    pub(crate) fn take_offer(&mut self, language: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let one_comes = self.is_looking(language);
        let taken = self.picking.as_ref().and_then(|open| open.view.update(cx, |view, _| view.take(one_comes)));
        let Some(choice) = taken.and_then(|index| self.environments.offered.get(index).cloned()) else { return };
        self.close_picker(window, cx);
        let works = self.environments.found.get(language).is_some_and(|found| matches!(found.used, Some(Ok(_))));
        if works && self.environments.chosen.get(language) == choice.as_ref() {
            return; // Taking it again would only stop the language server, which then reads the whole project anew.
        }
        match &choice {
            Some(choice) => self.environments.chosen.insert(language.into(), choice.clone()),
            None => self.environments.chosen.remove(language),
        };
        let (folder, kept) = (self.tree.root.clone(), choice.clone());
        let lost = "Used until you close this folder, because your choice could not be kept";
        self.keep(lost, move |state_dir| keep(state_dir, folder, language, kept), cx);
        // Nobody waits for the answer. Whether the choice can be used shows in what is asked next.
        drop(self.request(Request::ChooseEnvironment { language: language.into(), choice }, cx));
        self.ask_environment(language, cx);
    }

    /// The button in the bar on top. It names the language of the document in front and what that uses.
    pub(crate) fn render_environment(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let language = self.tools_language(cx)?;
        let used = self.environments.found.get(language).and_then(|found| found.used.as_ref());
        let text = match used {
            Some(Ok(name)) => format!("{language} · {name}"),
            Some(Err(_)) => format!("{language} · cannot be used"),
            None => language.to_owned(),
        };
        let warning = used.is_some_and(|used| used.is_err()).then(|| icon(WARNING, px(14.0), theme(cx).warning));
        let label = div().debug_selector(|| format!("environment:{text}")).max_w(px(200.0)).truncate();
        let sign = div().min_w_0().flex().items_center().gap(px(5.0)).children(warning);
        let sign = sign.child(label.child(with_keycaps(text.clone())));
        let button = sign_button("environment", format!("Tools: {text}"), Some(&ChooseTools), sign, false, cx)
            .h(px(24.0))
            .px_2()
            .min_w_0()
            .flex_shrink(self.shrink_of_names())
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.choose_tools(&ChooseTools, window, cx)));
        Some(button)
    }
}
