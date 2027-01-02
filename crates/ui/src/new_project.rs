//! "New project": a box that asks for the kind, the name and the place of a project, has it made, and opens it.
//!
//! A backend makes the files, because a disk can be slow and Git can run the user's hooks. There is none without an open folder, and the
//! one of the open folder has other work. So the box starts one of its own, asks it one thing, and lets it go. If that one dies, nothing
//! is asked again: a second try would find the half of the first.
//!
//! A folder of this name may have been there before, and the user may have trusted it. The new one is another folder. So everything kept
//! about the old one and the folders in it is forgotten on the disk before anything is made, and the new one opens with the question about
//! trust, whatever the disk says by then.
//!
//! The box for a clone is the same one, see [`clone`](crate::clone).
//!
//! The box is a part of the window and no [`Question`](crate::notice), because it has a field. Like a question it keeps the keyboard and
//! the mouse to itself: the whole window has other keys while it is open, see [`NEW_PROJECT`](crate::keys::NEW_PROJECT).

use crate::button::button;
use crate::clone::{Source, clone, left_over};
use crate::document::explain;
use crate::editor::{Edited, Editor};
use crate::find::{keep_one_line, render_field};
use crate::folders::{Next, why};
use crate::git::{Job, STOPPABLE, Work};
use crate::icon::{CHECK, icon};
use crate::keys::{LeavePanel, NextButton, OpenSelected, PreviousButton};
use crate::theme::theme;
use crate::workspace::Workspace;
use crate::{Link, environments, real_folder, running::OpenFile, state_file, title_bar, trust};
use futures::StreamExt;
use gpui::{
    App, AsyncWindowContext, Context, Div, Entity, FocusHandle, Role, ScrollHandle, SharedString, Stateful, Task,
    Toggled, WeakEntity, Window, div, prelude::*, px, rgb, rgba, transparent_black,
};
use protocol::{
    Event, NewEnvironment, Outbox, ProjectKind, Request, Response, ToBackend, ToUi, clone_address, project_name,
};
use std::io::{self, ErrorKind};
use std::path::{MAIN_SEPARATOR_STR, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use std::{env, fs};

const KINDS: [(ProjectKind, &str); 4] = [
    (ProjectKind::Empty, "Empty"),
    (ProjectKind::Python, "Python"),
    (ProjectKind::JavaScript, "JavaScript"),
    (ProjectKind::Rust, "Rust"),
];

/// The box while it is open.
pub(crate) struct NewProject {
    /// For a clone. Then the kind and the ticks mean nothing.
    pub source: Option<Source>,
    kind: ProjectKind,
    pub name: Entity<Editor>,
    /// The path of the folder in which the new one will be.
    around: String,
    repository: bool,
    /// Whether a Python project gets an environment.
    environment: bool,
    /// Whether that gets pytest. It is kept while there is to be no environment, and then means nothing.
    pytest: bool,
    problem: Option<Problem>,
    pub making: Option<Making>,
    /// What had the keyboard.
    before: FocusHandle,
    focus: FocusHandle,
    /// Around each line of the box, to bring the one into view that gets the keyboard. A low window does not show all of them.
    lines: [FocusHandle; 7],
    with_keyboard: Option<usize>,
    scroll: ScrollHandle,
}

/// Why there is no new project, or only a part of one.
pub(crate) struct Problem {
    pub text: String,
    /// A folder that is there, and that the user may want to open.
    pub folder: Option<String>,
    /// Whether that folder was made just now.
    pub is_new: bool,
}

impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self { text, folder: None, is_new: false }
    }
}

/// A project that is being made.
pub(crate) struct Making {
    path: String,
    /// When it began, or when Stop was pressed.
    since: Instant,
    /// What is done now, if that takes longer than the files and Git.
    step: Option<String>,
    /// How much of that is done, if Git says it.
    percent: Option<u8>,
    /// `None` until something can have been made.
    outbox: Option<Arc<Outbox>>,
    is_stopping: bool,
    /// Ends with this.
    _work: Task<()>,
}

impl Drop for Making {
    /// Ends the backend, whether it is done or not.
    fn drop(&mut self) {
        self.outbox.iter().for_each(|outbox| outbox.close());
    }
}

/// A project that is there.
pub(crate) struct Made {
    /// "The new project" or "The clone".
    pub what: &'static str,
    pub folder: String,
    pub main_file: Option<&'static str>,
    /// A sentence about each thing that it should have and has not.
    pub missing: Vec<String>,
}

impl Made {
    fn says(&self) -> String {
        let place = format!("{} is in {}.", self.what, self.folder);
        [&[place], &self.missing[..]].concat().join(" ")
    }
}

/// Where projects go if no folder was opened yet. It is the only folder that is made if it is missing: any other was there when it was
/// chosen, and its disk may be gone.
fn projects() -> String {
    let home = env::home_dir().unwrap_or_else(|| MAIN_SEPARATOR_STR.into());
    home.join("Projects").to_string_lossy().into_owned()
}

/// What [`find_place`] finds.
pub(crate) type Place = Task<Result<(String, bool), Problem>>;

/// The real path of the new folder, and whether the one around it must be made too. It asks the disk, which can take long.
fn find_place(around: &str, name: &str) -> Result<(String, bool), Problem> {
    let chosen = Path::new(around);
    let (real, is_missing) = match fs::read_dir(chosen) {
        Ok(_) => (real_folder(chosen), false),
        Err(error) if error.kind() == ErrorKind::NotFound && around == projects() => {
            (chosen.parent().map(real_folder).unwrap_or_default().join("Projects"), true)
        }
        Err(error) => return Err(format!("{around} cannot be used: {}", why(&error)).into()),
    };
    let path = real.join(name).into_os_string().into_string();
    let path = path.map_err(|path| format!("{}: a name that is not valid Unicode cannot be used", path.display()))?;
    // Not where a link leads: one that leads nowhere is in the way too.
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((path, is_missing)),
        Err(error) => Err(format!("{path} cannot be used: {}", why(&error)).into()),
        Ok(_) if Path::new(&path).is_dir() => {
            Err(Problem { text: format!("There is a folder {path} already."), folder: Some(path), is_new: false })
        }
        Ok(_) => Err(format!("There is something else at {path} already.").into()),
    }
}

/// Forgets whether the user trusts a folder and which tools they chose for it, also for each folder in it.
fn forget(state_dir: &Path, folder: &str) -> io::Result<()> {
    state_file::forget_folder(state_dir, trust::FILE, folder)?;
    state_file::forget_folder(state_dir, environments::FILE, folder)
}

const NEW_PROJECT: &str = "The new project";

/// Opening and closing the box.
impl Workspace {
    pub(crate) fn ask_for_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_box(None, window, cx);
    }

    pub(crate) fn form_field(label: &'static str, cx: &mut Context<Self>) -> Entity<Editor> {
        let field = cx.new(|cx| {
            let mut field = Editor::field(label, "", cx);
            field.focus = field.focus.tab_stop(true);
            field
        });
        cx.subscribe(&field, |workspace, field, _: &Edited, cx| {
            workspace.user_acted(cx); // Input methods write without a key.
            keep_one_line(&field, cx);
            workspace.follow_address(cx);
            workspace.change_project(|new| new.problem = None, cx);
        })
        .detach();
        field
    }

    pub(crate) fn open_box(&mut self, source: Option<Source>, window: &mut Window, cx: &mut Context<Self>) {
        // A folder that was chosen before this does not open behind the box.
        (self.looking_at, self.opening) = (Task::ready(()), None);
        let newest = Some(&self.tree.root).filter(|root| !root.is_empty());
        let newest = newest.or_else(|| Some(&self.recent.as_ref()?.first()?.path));
        let around = newest.and_then(|folder| Some(Path::new(folder).parent()?.to_string_lossy().into_owned()));
        let before = window.focused(cx).unwrap_or(self.focus.clone());
        self.new_project = Some(NewProject {
            source,
            kind: ProjectKind::Empty,
            name: Self::form_field("Name", cx),
            around: around.unwrap_or_else(projects),
            repository: true,
            environment: true,
            pytest: true,
            problem: None,
            making: None,
            before,
            focus: cx.focus_handle(),
            lines: std::array::from_fn(|_| cx.focus_handle()),
            with_keyboard: None,
            scroll: ScrollHandle::new(),
        });
        self.focus_document(window, cx);
        cx.notify();
    }

    /// Changes what the form says, but not while that project is being made.
    fn change_project(&mut self, change: impl FnOnce(&mut NewProject), cx: &mut Context<Self>) {
        if let Some(new) = self.new_project.as_mut().filter(|new| new.making.is_none()) {
            change(new);
        }
        cx.notify();
    }

    /// Closes the box, but not while a project is being made: then nobody would hear how that ends.
    fn leave_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_project.as_ref().is_some_and(|new| new.making.is_none()) {
            self.close_new_project(window, cx);
        }
    }

    fn close_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(new) = self.new_project.take() {
            window.focus(&new.before, cx);
        }
        cx.notify();
    }

    fn choose_around(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_project.as_ref().is_none_or(|new| new.making.is_some()) {
            return;
        }
        self.pick_folder(window, cx, |workspace, folder, _, cx| {
            let folder = folder.and_then(|folder| {
                let shown = folder.display().to_string();
                let folder = folder.into_os_string().into_string();
                folder.map_err(|_| format!("{shown}: a name that is not valid Unicode cannot be used"))
            });
            workspace.change_project(
                |new| match folder {
                    Ok(folder) => (new.around, new.problem) = (folder, None),
                    Err(reason) => new.problem = Some(reason.into()),
                },
                cx,
            );
        });
    }
}

impl NewProject {
    /// From top to bottom.
    pub fn fields(&self) -> impl Iterator<Item = &Entity<Editor>> {
        self.source.iter().map(|source| &source.address).chain([&self.name])
    }

    /// What is wrong with the address, if there is one.
    fn check_address(&self, cx: &Context<Workspace>) -> Result<(), String> {
        let Some(source) = &self.source else { return Ok(()) };
        clone_address(&source.wanted(cx).0).map(drop).map_err(Into::into)
    }

    /// What a screen reader hears of each part of the form meanwhile.
    fn frozen(&self) -> &'static str {
        match self.source {
            Some(_) => "Unavailable while the repository is being cloned",
            None => "Unavailable while the project is being made",
        }
    }

    /// The path of the new folder, or what is wrong with the address or the name.
    fn planned(&self, cx: &Context<Workspace>) -> Result<String, String> {
        self.check_address(cx)?;
        let name = self.name.read(cx).document.text();
        let name = name.trim();
        if name.is_empty() {
            let what = if self.source.is_some() { "folder" } else { "project" };
            return Err(format!("Give the {what} a name."));
        }
        project_name(name).map_err(|error| format!("This name cannot be used: {error}."))?;
        Ok(Path::new(&self.around).join(name).to_string_lossy().into_owned())
    }
}

/// Making the project.
impl Workspace {
    fn create_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new) = self.new_project.as_mut().filter(|new| new.making.is_none()) else { return };
        let Ok(path) = new.planned(cx) else {
            let wrong = if new.check_address(cx).is_err() { new.fields().next() } else { None };
            return window.focus(&wrong.unwrap_or(&new.name).read(cx).focus.clone(), cx); // The box says what is wrong with it.
        };
        let (around, name) = (new.around.clone(), new.name.read(cx).document.text().trim().to_owned());
        let environment = match (new.kind, new.environment, new.pytest) {
            (ProjectKind::Python, true, true) => NewEnvironment::WithPytest,
            (ProjectKind::Python, true, false) => NewEnvironment::Empty,
            _ => NewEnvironment::No,
        };
        let (kind, repository) = (new.kind, new.repository);
        let source = new.source.as_ref().map(|source| source.wanted(cx));
        let place = cx.background_spawn(async move { find_place(&around, &name) });
        let work = cx.spawn_in(window, async move |workspace, cx| {
            let result = match source {
                Some((address, finished)) => clone(&workspace, place, address, finished, cx).await,
                None => make(&workspace, place, kind, repository, environment, cx).await,
            };
            let _ = workspace.update_in(cx, |workspace, window, cx| match result {
                Ok(made) => workspace.project_was_made(made, window, cx),
                Err(problem) => workspace.project_failed(problem, cx),
            });
        });
        let since = cx.background_executor().now();
        let frozen = new.frozen();
        new.fields().for_each(|field| {
            field.update(cx, |field, _| {
                field.document.set_read_only(Some(frozen.into()));
                field.composing.clear(); // Or the next key after a failure takes the place of a word that an input method left.
            });
        });
        new.problem = None;
        new.making =
            Some(Making { path, since, step: None, percent: None, outbox: None, is_stopping: false, _work: work });
        new.scroll.scroll_to_bottom(); // In a low window, for what it says now.
        Self::draw_when_stoppable(cx);
    }

    /// Draws the window now, and again when Stop can be pressed the next time.
    fn draw_when_stoppable(cx: &mut Context<Self>) {
        cx.notify();
        cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(STOPPABLE).await;
            let _ = workspace.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Starts the backend for the new project and asks it for that.
    fn ask_to_create(&mut self, body: Request) -> Result<Link, Problem> {
        // Git could replace files that come into the working copy after it has begun, and that can be larger than the open folder. Only the
        // backend of that folder takes turns with it, and neither a switch nor a pull begins while this box is open.
        if matches!(self.git.work, Some(Work { job: Job::Switch(_), .. })) {
            return Err("Nothing was made, because Git is still switching the branch.".to_owned().into());
        }
        if matches!(self.git.remote, Some(Work { job: Job::Pull, .. })) {
            return Err("Nothing was made, because Git is still pulling.".to_owned().into());
        }
        let started = (self.backend.connect)();
        let link =
            started.map_err(|error| format!("Nothing was made, because the backend cannot be started: {error}"))?;
        link.outbox.push(ToBackend::Request { id: 1, body });
        if let Some(making) = self.new_project.as_mut().and_then(|new| new.making.as_mut()) {
            making.outbox = Some(link.outbox.clone());
        }
        Ok(link)
    }

    fn project_failed(&mut self, problem: Problem, cx: &mut Context<Self>) {
        let Some(new) = &mut self.new_project else { return };
        new.fields().for_each(|field| field.update(cx, |field, _| field.document.set_read_only(None)));
        (new.making, new.problem) = (None, Some(problem));
        new.scroll.scroll_to_bottom(); // In a low window.
        cx.notify();
    }

    /// The first time, it stops the program that runs, and the answer says what there is. If even that does not come, such as from a disk
    /// that is gone, the second time gives up. A double click is no second time.
    fn stop_making(&mut self, cx: &mut Context<Self>) {
        let is_cloning = self.is_cloning();
        let Some(making) = self.new_project.as_mut().and_then(|new| new.making.as_mut()) else { return };
        if !making.can_stop(cx) {
            return;
        }
        let text = match &making.outbox {
            Some(outbox) if !making.is_stopping => {
                outbox.push(ToBackend::Request { id: 2, body: Request::StopGit });
                (making.is_stopping, making.since) = (true, cx.background_executor().now());
                return Self::draw_when_stoppable(cx);
            }
            Some(_) if is_cloning => left_over(&making.path),
            Some(_) => format!("Nobody knows how much of the project was made. Look at {} first.", making.path),
            None => "Nothing was made.".into(),
        };
        self.project_failed(text.into(), cx);
    }

    fn project_was_made(&mut self, made: Made, window: &mut Window, cx: &mut Context<Self>) {
        self.close_new_project(window, cx);
        // The window may be closing. That question is about what was open, and its answer must neither open another folder nor trust it.
        let is_asking = window.has_active_prompt();
        if self.store.is_none() && !is_asking {
            return self.open_made(made, window, cx);
        }
        // The user sees this only if they stay here after all.
        self.tell(made.says(), cx);
        if !is_asking {
            self.end_for(Next::Project(made), window, cx);
        }
    }

    /// Opens the new project in a window without a folder, with its main file in front, so that F5 knows what to run.
    pub(crate) fn open_made(&mut self, made: Made, window: &mut Window, cx: &mut Context<Self>) {
        if !made.missing.is_empty() {
            self.tell(made.says(), cx);
        }
        let file = made.main_file.map(|name| {
            let path: PathBuf = Path::new(&made.folder).join(name).components().collect();
            OpenFile { path: path.to_string_lossy().into_owned(), point: None }
        });
        self.open_after_writes(made.folder, file, window, cx);
        self.opens_new = true;
    }
}

/// Forgets what was kept about the path, and then asks a backend for the new folder. Returns the path and the connection.
pub(crate) async fn ask_for(
    workspace: &WeakEntity<Workspace>,
    place: Place,
    body: impl FnOnce(String, bool) -> Request,
    cx: &mut AsyncWindowContext,
) -> Result<(String, Link), Problem> {
    let (path, parent) = place.await?;
    let gone = |_| Problem::from("The window was closed.".to_owned());
    let folder = path.clone();
    let forgotten = workspace.update(cx, |workspace, _| workspace.state_writer.run(move |dir| forget(dir, &folder)));
    forgotten.map_err(gone)?.await.unwrap_or_else(|_| Err(ErrorKind::BrokenPipe.into())).map_err(|error| {
        format!("Nothing was made, because the answers about an earlier folder {path} could not be taken back: {error}")
    })?;
    let body = body(path.clone(), parent);
    let link = workspace.update(cx, |workspace, _| workspace.ask_to_create(body)).map_err(gone)??;
    Ok((path, link))
}

async fn make(
    workspace: &WeakEntity<Workspace>,
    place: Place,
    kind: ProjectKind,
    repository: bool,
    environment: NewEnvironment,
    cx: &mut AsyncWindowContext,
) -> Result<Made, Problem> {
    let body = |path, parent| Request::CreateProject { path, kind, parent, repository, environment };
    let (path, mut link) = ask_for(workspace, place, body, cx).await?;
    let reason = loop {
        match link.receive.next().await {
            Some(ToUi::Response {
                id: 1,
                result: Ok(Response::ProjectCreated { without_repository, without_environment, without_pytest }),
            }) => {
                let has_environment = environment != NewEnvironment::No && without_environment.is_none();
                let mut missing = Vec::new();
                missing
                    .extend(without_environment.map(|why| format!("It has no virtual environment. {}", explain(why))));
                missing.extend(without_pytest.map(|why| format!("pytest is not installed. {}", explain(why))));
                if has_environment {
                    missing.extend(choose_environment(workspace, path.clone(), cx).await.err());
                }
                // The last one, because what Git says is no whole sentence.
                missing.extend(without_repository.map(|why| format!("It has no Git repository: {}", explain(why))));
                return Ok(Made { what: NEW_PROJECT, folder: path, main_file: kind.main_file(), missing });
            }
            Some(ToUi::Event(Event::MakingEnvironment)) => {
                says_step(workspace, "Creating the environment…".into(), None, cx);
            }
            Some(ToUi::Event(Event::AddingPytest)) => {
                says_step(workspace, "Downloading pytest…".into(), None, cx);
            }
            Some(ToUi::Response { id: 1, result: Err(failure) }) => break explain(failure),
            Some(_) => {} // Which programs run, and the answer to Stop.
            None => break "the backend ended meanwhile".into(),
        }
    };
    let folder = path.clone();
    let is_there = cx.background_spawn(async move { Path::new(&folder).is_dir() }).await;
    if !is_there {
        return Err(format!("The project was not made: {reason}").into());
    }
    let text = format!("The project in {path} is not complete: {reason}");
    Err(Problem { text, folder: Some(path), is_new: true })
}

pub(crate) fn says_step(
    workspace: &WeakEntity<Workspace>,
    step: String,
    percent: Option<u8>,
    cx: &mut AsyncWindowContext,
) {
    let _ = workspace.update(cx, |workspace, cx| {
        if let Some(making) = workspace.new_project.as_mut().and_then(|new| new.making.as_mut()) {
            (making.step, making.percent) = (Some(step), percent);
        }
        cx.notify();
    });
}

/// Keeps the new environment as the one that the user has chosen for the folder. If superedit was started in another one, that would
/// count otherwise.
async fn choose_environment(
    workspace: &WeakEntity<Workspace>,
    folder: String,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    let place = Path::new(&folder).join(".venv").to_string_lossy().into_owned();
    let keep = move |state_dir: &Path| environments::keep(state_dir, folder, "Python", Some(place));
    let Ok(kept) = workspace.update(cx, |workspace, _| workspace.state_writer.run(keep)) else { return Ok(()) };
    let kept = kept.await.unwrap_or_else(|_| Err(ErrorKind::BrokenPipe.into()));
    kept.map_err(|error| format!("Choose .venv in the bar on top yourself, because that could not be kept: {error}."))
}

impl Making {
    fn can_stop(&self, cx: &Context<Workspace>) -> bool {
        cx.background_executor().now().duration_since(self.since) >= STOPPABLE
    }
}

/// Drawing it.
impl Workspace {
    /// Brings the line into view that has got the keyboard. After that, the mouse can scroll to another one.
    pub(crate) fn follow_keyboard_in_project(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(new) = &mut self.new_project else { return };
        let now = new.lines.iter().position(|line| line.contains_focused(window, cx));
        if now != new.with_keyboard {
            new.with_keyboard = now;
            now.into_iter().for_each(|line| new.scroll.scroll_to_item(line));
        }
    }

    pub(crate) fn render_new_project(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let new = self.new_project.as_ref()?;
        let theme = theme(cx);
        let is_frozen = new.making.is_some();
        let form = |part: Stateful<Div>| part.when(is_frozen, |part| part.aria_description(new.frozen()));
        let is_clone = new.source.is_some();
        let called = |label: &'static str| div().w(px(if is_clone { 56.0 } else { 40.0 })).flex_none().child(label);

        let kinds = KINDS.map(|(kind, name)| {
            let choose = form(button(name, name, cx)).aria_toggled(toggled(kind == new.kind));
            let choose = choose.on_click(cx.listener(move |workspace, _, _, cx| {
                workspace.change_project(|new| (new.kind, new.problem) = (kind, None), cx);
            }));
            choose.when(kind != new.kind, |choose| choose.bg(transparent_black()).border_color(transparent_black()))
        });
        let kinds = div().id("kinds").role(Role::Group).aria_label("Kind").flex().flex_wrap().gap_1().children(kinds);
        let name = render_field(&new.name, window, cx).max_w_full();
        let around = new.around.clone();
        let choose = button("around", "Choose…", cx)
            .aria_label(format!("In {around}. Choose another folder"))
            .on_click(cx.listener(|workspace, _, window, cx| workspace.choose_around(window, cx)));
        // All of a long path is in the line below.
        let around = div().debug_selector(|| format!("around:{around}")).flex_1().min_w_0().truncate().child(around);
        let planned = new.planned(cx);
        let plan = planned.as_ref().map_or_else(Clone::clone, |path| format!("It will be in {path}"));
        let says = div().id("plan").debug_selector(|| format!("new project says:{plan}")).role(Role::Status);
        // Without a least width a long path takes more lines instead of going out of the box.
        let says = says.aria_label(plan.clone()).flex_1().min_w_0().text_color(rgb(theme.faint_text));
        let flip =
            cx.listener(|workspace, _, _, cx| workspace.change_project(|new| new.repository = !new.repository, cx));
        let flip_environment =
            cx.listener(|workspace, _, _, cx| workspace.change_project(|new| new.environment = !new.environment, cx));
        // Without an environment a press does nothing.
        let flip_pytest =
            cx.listener(|workspace, _, _, cx| workspace.change_project(|new| new.pytest ^= new.environment, cx));
        let environment = form(tick("Create a virtual environment", new.environment, cx)).on_click(flip_environment);
        let (why, colour) = match new.environment {
            true => ("Add pytest (downloads it from PyPI)", theme.text),
            false => ("Add pytest (needs the virtual environment)", theme.faint_text),
        };
        let pytest = tick(why, new.environment && new.pytest, cx).text_color(rgb(colour));
        let for_python = [div().child(environment), div().pl(px(24.0)).child(form(pytest).on_click(flip_pytest))];
        let for_python = for_python.into_iter().filter(|_| new.kind == ProjectKind::Python);
        let repository = div().child(form(tick("Create a Git repository", new.repository, cx)).on_click(flip));
        let name = div().child(called("Name")).child(name);
        let around = div().child(called("In")).child(around).child(form(choose));
        let says = div().child(says.child(plan.clone()));
        let lines: Vec<_> = match &new.source {
            Some(source) => {
                let address = render_field(&source.address, window, cx).max_w_full();
                vec![div().child(called("Address")).child(address), around, name, says]
            }
            None => {
                let kinds = div().child(called("Kind")).child(kinds);
                [kinds, name, around, says, repository].into_iter().chain(for_python).collect()
            }
        };
        let lines = lines.into_iter().zip(&new.lines).map(|(line, focus)| {
            // A click beside a button leaves the keyboard where it is.
            let line = line.track_focus(focus).on_any_mouse_down(|_, window, _| window.prevent_default());
            line.flex_none().flex().items_center().gap_2().when(is_frozen, |line| line.opacity(0.5))
        });
        let news = match (&new.making, &new.problem) {
            (Some(making), _) if making.is_stopping => {
                let is_git = is_clone || new.repository && making.step.is_none();
                Some(if is_git { "Stopping Git…" } else { "Stopping…" }.into())
            }
            (Some(Making { step: Some(step), .. }), _) => Some(step.clone()),
            (Some(making), _) => Some(format!("{} {}…", if is_clone { "Cloning into" } else { "Making" }, making.path)),
            (None, problem) => problem.as_ref().map(|problem| problem.text.clone()),
        };
        // A screen reader says each step once, and not each percentage.
        let percent = new.making.as_ref().filter(|making| !making.is_stopping).and_then(|making| making.percent);
        let news = news.map(|said| {
            let text = percent.map_or(said.clone(), |percent| format!("{said}: {percent}%"));
            let is_bad = new.problem.is_some();
            let (colour, role) = if is_bad { (theme.error, Role::Alert) } else { (theme.faint_text, Role::Status) };
            let line = div().id("news").debug_selector(|| format!("new project news:{text}")).flex_none();
            line.role(role).aria_label(said).text_color(rgb(colour)).child(text)
        });
        // They can have a very long path, and the buttons below them must stay in the window.
        let words = div().id("words").flex().flex_col().gap_2().overflow_y_scroll().track_scroll(&new.scroll);

        let open = new.problem.as_ref().and_then(|problem| Some((problem.folder.clone()?, problem.is_new)));
        let open = open.map(|(folder, is_new)| {
            let open = button("open made", "Open it", cx).aria_label(format!("Open {folder}"));
            open.on_click(cx.listener(move |workspace, _, window, cx| {
                if is_new {
                    let what = if is_clone { "The clone" } else { NEW_PROJECT };
                    let made = Made { what, folder: folder.clone(), main_file: None, missing: Vec::new() };
                    return workspace.project_was_made(made, window, cx);
                }
                workspace.close_new_project(window, cx);
                workspace.go_to_folder(folder.clone().into(), false, window, cx);
            }))
        });
        let cancel = button("cancel", "Cancel", cx)
            .on_click(cx.listener(|workspace, _, window, cx| workspace.leave_new_project(window, cx)));
        let leave = match &new.making {
            None => Some(cancel),
            // After the first press it stays and does nothing for a moment, so that the keyboard stays on it.
            Some(making) => (making.is_stopping || making.can_stop(cx)).then(|| {
                let label = if making.is_stopping && making.can_stop(cx) { "Stop waiting" } else { "Stop" };
                button("stop", label, cx).on_click(cx.listener(|workspace, _, _, cx| workspace.stop_making(cx)))
            }),
        };
        // It stays while it does nothing, so that the keyboard stays on it.
        let create = button("create", if is_clone { "Clone" } else { "Create" }, cx)
            .aria_description(if is_frozen { new.frozen().into() } else { plan })
            .when(planned.is_err() || is_frozen, |create| create.text_color(rgb(theme.faint_text)))
            .on_click(cx.listener(|workspace, _, window, cx| workspace.create_project(window, cx)));
        let buttons = div().flex_none().flex().flex_wrap().justify_end().gap_2().pt_2();

        let title = if is_clone { "Clone a repository" } else { "New project" };
        let row = title_bar::height(window);
        let frame = div().p_4().flex().flex_col().gap_2().w(px(500.0)).max_w_full().max_h_full();
        let frame = frame.rounded_lg().border_1().border_color(rgb(theme.border)).bg(rgb(theme.panel));
        let frame = frame
            .id("project box")
            .debug_selector(|| "new project".into())
            .role(Role::Dialog)
            .aria_label(title)
            .track_focus(&new.focus)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_action(cx.listener(|workspace, _: &NextButton, window, cx| workspace.go_round(true, window, cx)))
            .on_action(cx.listener(|workspace, _: &PreviousButton, window, cx| workspace.go_round(false, window, cx)))
            .on_action(cx.listener(|workspace, _: &OpenSelected, window, cx| workspace.create_project(window, cx)))
            .on_action(cx.listener(|workspace, _: &LeavePanel, window, cx| workspace.leave_new_project(window, cx)))
            .child(div().flex_none().text_size(px(15.0)).child(title))
            .child(words.children(lines).children(news))
            .child(buttons.children(open).children(leave).child(create));
        let behind = div().absolute().top(row).h(window.viewport_size().height - row).w_full().occlude();
        Some(behind.flex().items_center().justify_center().bg(rgba(0x00000080)).child(frame))
    }

    /// Moves the keyboard to the next button of the box, or to the one before. What is behind the box gets none.
    fn go_round(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new) = &self.new_project else { return };
        let go = if is_forward { Window::focus_next } else { Window::focus_prev };
        go(window, cx);
        let first = window.focused(cx);
        while !new.focus.contains_focused(window, cx) {
            go(window, cx);
            if window.focused(cx) == first {
                return; // Nothing in the box can have it.
            }
        }
    }
}

fn toggled(is_on: bool) -> Toggled {
    if is_on { Toggled::True } else { Toggled::False }
}

/// A box that can have a tick, and what that means.
pub(crate) fn tick(label: &'static str, is_on: bool, cx: &App) -> Stateful<Div> {
    let theme = theme(cx);
    let sign = div().flex_none().size(px(16.0)).border_1().border_color(rgb(theme.faint_text)).rounded_sm();
    let sign = sign.when(is_on, |sign| sign.child(icon(CHECK, px(14.0), theme.text)));
    let tick = button(SharedString::from(label), "", cx).debug_selector(|| format!("tick:{label}:{is_on}"));
    let tick = tick.role(Role::CheckBox).aria_label(label).aria_toggled(toggled(is_on));
    let tick = tick.px_1().bg(transparent_black()).border_color(transparent_black());
    tick.flex().items_center().gap_2().child(sign).child(div().min_w_0().child(label))
}
