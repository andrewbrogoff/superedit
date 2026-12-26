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
    (Language::Python, "Python", &[".venv", "pyvenv.cfg"]),
    (Language::Rust, "Rust", &["rust-toolchain", "rust-toolchain.toml"]),
    (Language::Zig, "Zig", &[]),
];

const UNTRUSTED: &str = "Tools are neither looked for nor started until you trust this folder.";

#[derive(Default)]
pub(crate) struct Environments {
    /// What the user chose for the open folder, by language.
    chosen: BTreeMap<String, String>,
    /// What the backend said last, by language.
    found: BTreeMap<&'static str, Found>,
    /// What each line of the open box chooses.
    offered: Vec<Option<String>>,
}

#[derive(Default)]
struct Found {
    /// The number of the newest request. The answer to an older one may not know the newest choice.
    asked: u64,
    /// What the bar shows, or why nothing can be used. `None` until the first answer.
    used: Option<Result<String, String>>,
    offers: Vec<Offer>,
}

impl Environments {
    /// What the backend must hear with the open folder. A new backend, or one for a folder with other trust, finds everything again.
    pub fn for_backend(&mut self) -> Vec<(String, String)> {
        self.found.clear();
        self.chosen.clone().into_iter().collect()
    }
}

fn keep(state_dir: &Path, folder: String, language: &str, choice: Option<String>) -> io::Result<()> {
    // Writing would throw away what the file holds for other folders.
    if state_file::is_damaged::<Kept>(state_dir, FILE) {
        let file = state_dir.join(FILE);
        return Err(io::Error::other(format!("{} is damaged. Delete it and choose again", file.display())));
    }
    state_file::change(state_dir, FILE, |kept: &mut Kept| {
        let of_folder = kept.entry(folder).or_default();
        match choice {
            Some(choice) => of_folder.insert(language.into(), choice),
            None => of_folder.remove(language),
        };
        kept.retain(|_, of_folder| !of_folder.is_empty());
    })
}

/// Knowing the tools.
impl Workspace {
    /// Takes over what the user chose for the folder that is being opened.
    pub(crate) fn recall_environments(&mut self, cx: &mut Context<Self>) {
        let chosen = state_file::read::<Kept>(&self.state_dir, FILE).remove(&self.tree.root).unwrap_or_default();
        self.environments = Environments { chosen, ..Environments::default() };
        if state_file::is_damaged::<Kept>(&self.state_dir, FILE) {
            let file = self.state_dir.join(FILE);
            let file = file.display();
            self.tell(
                format!("{file} is damaged, so the tools that you chose for folders are found automatically again"),
                cx,
            );
        }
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

    pub(crate) fn environment_came(&mut self, id: u64, result: Result<Response, Failure>, cx: &mut Context<Self>) {
        let Some(found) = self.environments.found.values_mut().find(|found| found.asked == id) else { return };
        let (used, offers) = match result {
            Ok(Response::Environment { used, offers }) => (used, offers),
            other => (Err(other.err().map_or(String::new(), explain)), Vec::new()),
        };
        (found.used, found.offers) = (Some(used), offers);
        self.show_offers(cx);
        cx.notify();
    }

    /// A project says in a few files which tools it wants. If one of them is new, changed or gone, what was found can be out of date.
    pub(crate) fn environment_file_changed(&mut self, path: &str, cx: &mut Context<Self>) {
        let name = Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let Some((_, language, _)) = LANGUAGES.iter().find(|(.., files)| files.contains(&name)) else { return };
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
        let hint = "A part of a name, or a whole path".into();
        self.open_picker(Purpose::Tools(language), "Choose the tools", hint, window, cx);
        self.ask_environment(language, cx);
        self.show_offers(cx);
    }

    /// Shows what fits the text of the field, if the box for tools is open.
    pub(crate) fn show_offers(&mut self, cx: &mut Context<Self>) {
        let Some((view, Purpose::Tools(language))) = self.picking.as_ref().map(|open| (&open.view, open.purpose))
        else {
            return;
        };
        let typed = view.read(cx).text(cx).trim().to_owned();
        let is_trusted = self.trusted == Some(true);
        // An answer from before a new choice is shown until the next one is there.
        let found = self.environments.found.get(language).filter(|found| is_trusted && found.used.is_some());
        let known = found.map_or(&[][..], |found| &found.offers);
        let fits = |offer: &&Offer| {
            [&offer.name, &offer.about].iter().any(|text| text.to_lowercase().contains(&typed.to_lowercase()))
        };
        let mut offers: Vec<Offer> = known.iter().filter(fits).cloned().collect();
        if found.is_some() && !typed.is_empty() && !known.iter().any(|offer| offer.choice.as_ref() == Some(&typed)) {
            let about = "Enter takes what you typed. Give a whole path, or a name that the tools of the language know.";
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
        let rows = offers.into_iter().map(|offer| Row { label: offer.name, detail: offer.detail, about: offer.about });
        view.clone().update(cx, |view, cx| view.show(rows.collect(), news, false, cx));
    }

    /// Takes the chosen line of the box.
    pub(crate) fn take_offer(&mut self, language: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let taken = self.picking.as_ref().and_then(|open| open.view.update(cx, |view, _| view.take(false)));
        let Some(choice) = taken.and_then(|index| self.environments.offered.get(index).cloned()) else { return };
        self.close_picker(window, cx);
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
            .flex_shrink(1.0)
            .rounded_md()
            .on_click(cx.listener(|workspace, _, window, cx| workspace.choose_tools(&ChooseTools, window, cx)));
        Some(button)
    }
}
