//! The library panel on the left: the sounds that ship with the app and the user's own, to
//! search and to hear.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use daw_core::{
    Added, CoreError, Folder, Library, Sample, Sound, add_to_library, create_folder, library_dir,
    library_search_dirs, load_sample, scan_library, scan_user_library, user_library_dir,
};
use iced::widget::operation::{self, AbsoluteOffset};
use iced::widget::{
    self, Canvas, Space, button, column, container, mouse_area, row, scrollable, slider, stack,
    text_input, tooltip,
};
use iced::{Alignment, Element, Length, Task, mouse};

use crate::app::{App, Message};
use crate::dock::external_card::clipped;
use crate::dock::plugin_popup::matches;
use crate::layout;
use crate::library_drag::{DragMessage, LibraryDrag};
use crate::theme::{self, Icon};
use crate::widgets::waveform::Waveform;

/// The name of the user's own folder in the list.
const USER_ROOT_NAME: &str = "My Library";
const ROW_HEIGHT: f32 = 22.0;
const INDENT: f32 = 12.0;
const GAP: f32 = 6.0;
const PADDING: f32 = 10.0;
const WAVEFORM_HEIGHT: f32 = 34.0;
const VOLUME_RANGE_DB: (f32, f32) = (-36.0, 6.0);
pub const DEFAULT_VOLUME_DB: f32 = -6.0;

#[derive(Debug, Clone, PartialEq)]
pub enum BrowserMessage {
    /// Shows or hides the panel.
    Toggle,
    Search(String),
    /// Keeps one category, or all of them for `None`.
    Chip(Option<String>),
    /// Opens or closes a folder.
    Folder(String),
    /// Opens or closes a folder of the user's library.
    UserFolder(PathBuf),
    /// Opens the field that names a new folder.
    NewFolder,
    NewFolderName(String),
    CreateFolder,
    ChooseFiles,
    ChooseFolders,
    /// Copies files and folders into the user's library.
    Add(Vec<PathBuf>),
    /// A file or folder let go on the window, one message for each.
    Dropped(PathBuf),
    /// Copies everything that was dropped together.
    AddDropped,
    /// A copy into `into` has finished.
    Added {
        into: PathBuf,
        added: Added,
    },
    Pick(PathBuf),
    /// Up or Down.
    Step(isize),
    /// Right opens a folder, Left closes it.
    Expand(bool),
    TogglePreview,
    Volume(f32),
    VolumeReleased,
    /// Puts the sound at the cursor on the pad shown, or else in the song: a double-click or
    /// Enter.
    Use,
    ResizeHover(bool),
    /// A press on the panel's right edge.
    ResizeStart,
    /// The pointer's x while the edge is dragged.
    ResizeTo(f32),
    ResizeEnd,
    /// A double-click on the edge.
    ResizeReset,
}

/// The row the arrows move from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cursor {
    /// `kit` or `kit/category`.
    Folder(String),
    UserFolder(PathBuf),
    Sound(PathBuf),
}

#[derive(Debug)]
pub struct Browser {
    pub open: bool,
    pub preview_on: bool,
    pub volume_db: f32,
    /// The folder the sounds were read from.
    dir: Option<PathBuf>,
    library: Library,
    /// The user's own library, `None` until it is read.
    user: Option<Folder>,
    open_user: HashSet<PathBuf>,
    /// The name being typed for a new folder.
    pub new_folder: Option<String>,
    /// Dropped paths waiting to be copied together.
    dropped: Vec<PathBuf>,
    pub search: String,
    chip: Option<String>,
    open_folders: HashSet<String>,
    pub cursor: Option<Cursor>,
    /// The sound in the footer, with its name.
    loaded: Option<(String, Sample)>,
    /// The browser was the last thing used, so the arrows are its own.
    pub focused: bool,
    pub drag: LibraryDrag,
    /// The width chosen for the panel.
    pub width: f32,
    /// A drag of the right edge: the pointer's x and the width at its first move.
    pub resize: Option<Option<(f32, f32)>>,
    resize_hover: bool,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            open: true,
            preview_on: true,
            volume_db: DEFAULT_VOLUME_DB,
            dir: None,
            library: Library::default(),
            user: None,
            open_user: HashSet::new(),
            new_folder: None,
            dropped: Vec::new(),
            search: String::new(),
            chip: None,
            open_folders: HashSet::new(),
            cursor: None,
            loaded: None,
            focused: false,
            drag: LibraryDrag::default(),
            width: layout::DEFAULT_BROWSER_WIDTH,
            resize: None,
            resize_hover: false,
        }
    }
}

impl Browser {
    /// The kits of the library.
    pub(crate) fn kits(&self) -> &[daw_core::Kit] {
        &self.library.kits
    }

    /// Reads the library the app ships with and the user's own.
    pub fn scan(&mut self) {
        self.dir = library_dir();
        if let Some(dir) = &self.dir {
            self.set_library(scan_library(dir));
        }
        if let Some(dir) = user_library_dir() {
            self.set_user_dir(&dir);
        }
    }

    /// Reads the user's library from `dir`, showing what is directly in it.
    pub(crate) fn set_user_dir(&mut self, dir: &Path) {
        self.open_user.insert(dir.to_path_buf());
        self.user = Some(scan_user_library(dir));
    }

    pub(crate) fn user_root(&self) -> Option<PathBuf> {
        Some(self.user.as_ref()?.path.clone())
    }

    fn rescan_user(&mut self) {
        if let Some(user) = &self.user {
            self.user = Some(scan_user_library(&user.path));
        }
    }

    /// Where new and dropped files go: the folder at the cursor, or that of the sound at the
    /// cursor, when it is the user's, and otherwise the top of the user's library.
    fn destination(&self) -> Option<PathBuf> {
        let root = &self.user.as_ref()?.path;
        let at = match &self.cursor {
            Some(Cursor::UserFolder(path)) => Some(path.as_path()),
            Some(Cursor::Sound(path)) => path.parent(),
            Some(Cursor::Folder(_)) | None => None,
        };
        let inside = at.filter(|path| path.starts_with(root) && path.is_dir());
        Some(inside.unwrap_or(root).to_path_buf())
    }

    fn is_open(&self, folder: &Cursor) -> bool {
        match folder {
            Cursor::Folder(key) => self.open_folders.contains(key),
            Cursor::UserFolder(path) => self.open_user.contains(path),
            Cursor::Sound(_) => false,
        }
    }

    fn set_open(&mut self, folder: &Cursor, open: bool) {
        match folder {
            Cursor::Folder(key) if open => {
                self.open_folders.insert(key.clone());
            }
            Cursor::Folder(key) => {
                self.open_folders.remove(key);
            }
            Cursor::UserFolder(path) if open => {
                self.open_user.insert(path.clone());
            }
            Cursor::UserFolder(path) => {
                self.open_user.remove(path);
            }
            Cursor::Sound(_) => {}
        }
    }

    /// Shows `library` with its first kit and that kit's first category open.
    pub(crate) fn set_library(&mut self, library: Library) {
        self.open_folders.clear();
        if let Some(kit) = library.kits.first() {
            self.open_folders.insert(kit.name.clone());
            if let Some(category) = kit.categories.first() {
                let key = folder_key(&kit.name, &category.name);
                self.open_folders.insert(key);
            }
        }
        self.library = library;
    }

    pub(crate) fn rows(&self) -> Vec<Row<'_>> {
        let mut rows = rows(
            &self.library,
            &self.search,
            self.chip.as_deref(),
            &self.open_folders,
        );
        if let Some(user) = &self.user {
            let filter = UserFilter {
                search: &self.search,
                chip: self.chip.as_deref(),
                open: &self.open_user,
            };
            filter.push_rows(user, USER_ROOT_NAME, 0, &mut rows);
        }
        rows
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Row<'a> {
    Folder {
        key: String,
        name: &'a str,
        depth: u8,
        open: bool,
    },
    UserFolder {
        path: &'a Path,
        name: &'a str,
        depth: u8,
        open: bool,
    },
    Sound {
        sound: &'a Sound,
        /// Named in search results, which have no folders around them.
        kit: Option<&'a str>,
        depth: u8,
    },
}

impl Row<'_> {
    fn cursor(&self) -> Cursor {
        match self {
            Row::Folder { key, .. } => Cursor::Folder(key.clone()),
            Row::UserFolder { path, .. } => Cursor::UserFolder(path.to_path_buf()),
            Row::Sound { sound, .. } => Cursor::Sound(sound.path.clone()),
        }
    }
}

/// What of the user's library the list shows: as for the kits, but to any depth.
struct UserFilter<'f> {
    search: &'f str,
    chip: Option<&'f str>,
    open: &'f HashSet<PathBuf>,
}

impl UserFilter<'_> {
    fn push_rows<'a>(&self, folder: &'a Folder, name: &'a str, depth: u8, rows: &mut Vec<Row<'a>>) {
        let searching = !self.search.trim().is_empty();
        // Searching and a chip list the matches flat, without the folders inside.
        let flat = searching || self.chip.is_some();
        let open = self.open.contains(&folder.path);
        if !searching && (depth == 0 || !flat) {
            rows.push(Row::UserFolder {
                path: &folder.path,
                name,
                depth,
                open,
            });
            if !open {
                return;
            }
        }
        let inside = depth.saturating_add(1);
        for child in &folder.folders {
            self.push_rows(child, &child.name, inside, rows);
        }
        if self.chip.is_some_and(|chip| folder.name != chip) {
            return;
        }
        let found = folder.sounds.iter().filter(|sound| {
            !searching || matches(&format!("{} {}", folder.name, sound.name), self.search)
        });
        rows.extend(found.map(|sound| Row::Sound {
            sound,
            kit: searching.then_some(folder.name.as_str()),
            depth: match (searching, self.chip) {
                (true, _) => 0,
                (false, Some(_)) => 1,
                (false, None) => inside,
            },
        }));
    }
}

fn folder_key(kit: &str, category: &str) -> String {
    format!("{kit}/{category}")
}

/// The list as drawn: a tree, or while searching a flat list of the matches. A chip keeps one
/// category, whose sounds then sit right under their kit.
fn rows<'a>(
    library: &'a Library,
    search: &str,
    chip: Option<&str>,
    open: &HashSet<String>,
) -> Vec<Row<'a>> {
    let searching = !search.trim().is_empty();
    let mut rows = Vec::new();
    for kit in &library.kits {
        let categories = kit
            .categories
            .iter()
            .filter(|category| chip.is_none_or(|chip| category.name == chip));
        if searching {
            let found = categories
                .flat_map(|category| &category.sounds)
                .filter(|sound| matches(&format!("{} {}", kit.name, sound.name), search));
            rows.extend(found.map(|sound| Row::Sound {
                sound,
                kit: Some(&kit.name),
                depth: 0,
            }));
            continue;
        }
        let kit_open = open.contains(&kit.name);
        rows.push(Row::Folder {
            key: kit.name.clone(),
            name: &kit.name,
            depth: 0,
            open: kit_open,
        });
        if !kit_open {
            continue;
        }
        for category in categories {
            let mut depth = 1;
            if chip.is_none() {
                let key = folder_key(&kit.name, &category.name);
                let category_open = open.contains(&key);
                rows.push(Row::Folder {
                    key,
                    name: &category.name,
                    depth,
                    open: category_open,
                });
                if !category_open {
                    continue;
                }
                depth = 2;
            }
            rows.extend(category.sounds.iter().map(|sound| Row::Sound {
                sound,
                kit: None,
                depth,
            }));
        }
    }
    rows
}

/// The category names across all kits, each once, by name.
fn chips(library: &Library) -> Vec<&str> {
    let mut names: Vec<&str> = library
        .kits
        .iter()
        .flat_map(|kit| &kit.categories)
        .map(|category| category.name.as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

impl App {
    /// The room the panel takes at the left of the window: the chosen width, held to what the
    /// window can take now.
    pub(crate) fn browser_width(&self) -> f32 {
        if !self.browser.open {
            return 0.0;
        }
        // Zero until the window reports its size, which must not narrow the panel.
        let window = self.view.window_size.width;
        let widest = if window > 0.0 {
            layout::max_browser_width(window, self.view.inspector_open)
        } else {
            layout::MAX_BROWSER_WIDTH
        };
        self.browser.width.clamp(layout::MIN_BROWSER_WIDTH, widest)
    }

    fn resize_browser_to(&mut self, pointer_x: f32) {
        let width = self.browser_width();
        let Some(anchor) = self.browser.resize.as_mut() else {
            return;
        };
        let Some((anchor_x, anchor_width)) = *anchor else {
            *anchor = Some((pointer_x, width));
            return;
        };
        self.browser.width = anchor_width + pointer_x - anchor_x;
        self.browser.width = self.browser_width();
    }

    pub(crate) fn browser_message(&mut self, message: BrowserMessage) -> Task<Message> {
        // The panel's edge is not the list: it leaves the arrows where they are.
        let uses_list = !matches!(
            message,
            BrowserMessage::Toggle
                | BrowserMessage::ResizeHover(_)
                | BrowserMessage::ResizeStart
                | BrowserMessage::ResizeTo(_)
                | BrowserMessage::ResizeEnd
                | BrowserMessage::ResizeReset
                | BrowserMessage::NewFolderName(_)
                | BrowserMessage::Add(_)
                | BrowserMessage::Dropped(_)
                | BrowserMessage::AddDropped
                | BrowserMessage::Added { .. }
        );
        if uses_list {
            self.browser.focused = true;
        }
        match message {
            BrowserMessage::Toggle => {
                self.browser.open = !self.browser.open;
                if !self.browser.open {
                    self.browser.focused = false;
                    self.stop_preview();
                }
                self.save_view_prefs();
            }
            BrowserMessage::Search(search) => self.browser.search = search,
            BrowserMessage::Chip(chip) => self.browser.chip = chip,
            BrowserMessage::Folder(key) => self.toggle_folder(Cursor::Folder(key)),
            BrowserMessage::UserFolder(path) => self.toggle_folder(Cursor::UserFolder(path)),
            BrowserMessage::NewFolder => {
                self.browser.new_folder = Some(String::new());
                return operation::focus(new_folder_id());
            }
            BrowserMessage::NewFolderName(name) => {
                if let Some(typed) = self.browser.new_folder.as_mut() {
                    *typed = name;
                }
            }
            BrowserMessage::CreateFolder => self.create_library_folder(),
            BrowserMessage::ChooseFiles => return self.choose_sources(false),
            BrowserMessage::ChooseFolders => return self.choose_sources(true),
            BrowserMessage::Add(sources) => return self.add_sources(sources),
            BrowserMessage::Dropped(path) => {
                // A dialog is over the panel, so nothing can be dropped on it.
                if self.dialog.is_some() {
                    return Task::none();
                }
                let first = self.browser.dropped.is_empty();
                self.browser.dropped.push(path);
                // One drop of many files arrives as many messages: copy them together.
                if first {
                    return Task::done(send(BrowserMessage::AddDropped));
                }
            }
            BrowserMessage::AddDropped => {
                let dropped = std::mem::take(&mut self.browser.dropped);
                return self.add_sources(dropped);
            }
            BrowserMessage::Added { into, added } => self.show_added(&into, &added),
            BrowserMessage::Pick(path) => self.pick_sound(path),
            BrowserMessage::Step(by) => return self.step_browser(by),
            BrowserMessage::Expand(open) => self.expand_folder(open),
            BrowserMessage::TogglePreview => {
                self.browser.preview_on = !self.browser.preview_on;
                if !self.browser.preview_on {
                    self.stop_preview();
                }
                self.save_view_prefs();
            }
            BrowserMessage::Volume(db) => self.browser.volume_db = db,
            BrowserMessage::VolumeReleased => self.save_view_prefs(),
            BrowserMessage::Use => self.use_from_browser(),
            BrowserMessage::ResizeHover(hovered) => self.browser.resize_hover = hovered,
            // A new press replaces a drag whose release was lost.
            BrowserMessage::ResizeStart => self.browser.resize = Some(None),
            BrowserMessage::ResizeTo(x) => self.resize_browser_to(x),
            BrowserMessage::ResizeEnd => {
                if self.browser.resize.take().is_some() {
                    self.save_view_prefs();
                }
            }
            BrowserMessage::ResizeReset => {
                self.browser.resize = None;
                self.browser.width = layout::DEFAULT_BROWSER_WIDTH;
                self.save_view_prefs();
            }
        }
        Task::none()
    }

    fn toggle_folder(&mut self, folder: Cursor) {
        let open = self.browser.is_open(&folder);
        self.browser.set_open(&folder, !open);
        self.browser.cursor = Some(folder);
    }

    fn create_library_folder(&mut self) {
        let (Some(name), Some(parent)) = (&self.browser.new_folder, self.browser.destination())
        else {
            return;
        };
        match create_folder(&parent, name) {
            Ok(path) => {
                self.browser.new_folder = None;
                self.browser.open_user.insert(parent);
                self.browser.cursor = Some(Cursor::UserFolder(path));
                self.browser.rescan_user();
            }
            Err(error) => self.add_status(error.to_string()),
        }
    }

    /// Copies `sources` into the user's library away from the UI thread.
    fn add_sources(&mut self, sources: Vec<PathBuf>) -> Task<Message> {
        let Some(into) = self.browser.destination() else {
            return Task::none();
        };
        if sources.is_empty() {
            return Task::none();
        }
        let target = into.clone();
        Task::perform(
            async move { add_to_library(&sources, &target) },
            move |added| {
                send(BrowserMessage::Added {
                    into: into.clone(),
                    added,
                })
            },
        )
    }

    fn show_added(&mut self, into: &Path, added: &Added) {
        self.browser.open_user.insert(into.to_path_buf());
        self.browser.rescan_user();
        let folder = match &self.browser.user {
            Some(user) if user.path != into => into
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            _ => USER_ROOT_NAME.to_owned(),
        };
        let plural = if added.copied == 1 { "" } else { "s" };
        let mut message = format!("Added {} sound{plural} to {folder}.", added.copied);
        if added.skipped > 0 {
            message.push_str(&format!(" Non-audio files left out: {}.", added.skipped));
        }
        self.add_status(message);
        for failure in &added.failed {
            self.add_status(failure.clone());
        }
    }

    fn use_from_browser(&mut self) {
        let Some(Cursor::Sound(path)) = self.browser.cursor.clone() else {
            return;
        };
        match self.shown_pad() {
            Some((device, note)) => self.fill_pad(device, note, path),
            None => self.import_audio(path),
        }
    }

    /// Whether Enter means "use this sound" rather than what it does elsewhere.
    pub(crate) fn enter_uses_sound(&self) -> bool {
        self.session.is_some()
            && self.browser.open
            && self.browser.focused
            && self.browser.new_folder.is_none()
            && matches!(self.browser.cursor, Some(Cursor::Sound(_)))
    }

    /// Selects the sound, shows it in the footer and, with Preview on, plays it.
    fn pick_sound(&mut self, path: PathBuf) {
        let name = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let loaded = load_sample(&path);
        self.browser.cursor = Some(Cursor::Sound(path));
        match loaded {
            Ok(sample) => {
                self.browser.loaded = Some((name, sample));
                self.play_preview();
            }
            Err(error) => {
                self.browser.loaded = None;
                self.stop_preview();
                self.add_status(error.to_string());
            }
        }
    }

    /// Plays a file through the preview, leaving the list and the footer as they are.
    pub(crate) fn hear_sound(&mut self, path: &Path) {
        if !self.browser.preview_on {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match load_sample(path)
            .and_then(|sample| session.preview_sample(&sample, self.browser.volume_db))
        {
            Ok(()) | Err(CoreError::EngineUnavailable(_)) => {}
            Err(error) => self.add_status(error.to_string()),
        }
    }

    fn play_preview(&mut self) {
        let (Some(session), Some((_, sample))) = (self.session.as_mut(), &self.browser.loaded)
        else {
            return;
        };
        if !self.browser.preview_on {
            return;
        }
        match session.preview_sample(sample, self.browser.volume_db) {
            // Without sound, which was already said, the list still browses.
            Ok(()) | Err(CoreError::EngineUnavailable(_)) => {}
            Err(error) => self.add_status(error.to_string()),
        }
    }

    fn stop_preview(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.stop_preview();
        }
    }

    /// Moves the cursor `by` rows, stopping at both ends, and previews a sound it lands on.
    fn step_browser(&mut self, by: isize) -> Task<Message> {
        let rows = self.browser.rows();
        let at = self
            .browser
            .cursor
            .as_ref()
            .and_then(|cursor| rows.iter().position(|row| row.cursor() == *cursor));
        let next = match at {
            Some(at) => at.saturating_add_signed(by).min(rows.len() - 1),
            None if rows.is_empty() => return Task::none(),
            None => 0,
        };
        let cursor = rows[next].cursor();
        // Keeps a few rows above the cursor in view.
        let y = next.saturating_sub(3) as f32 * ROW_HEIGHT;
        drop(rows);
        match cursor {
            Cursor::Sound(path) if at != Some(next) => self.pick_sound(path),
            cursor => self.browser.cursor = Some(cursor),
        }
        operation::scroll_to(list_id(), AbsoluteOffset { x: 0.0, y })
    }

    /// Opens or closes the folder at the cursor. Left on a sound closes the folder it is in.
    fn expand_folder(&mut self, open: bool) {
        let rows = self.browser.rows();
        let Some(at) = rows
            .iter()
            .position(|row| Some(row.cursor()) == self.browser.cursor)
        else {
            return;
        };
        let folder = match &rows[at] {
            Row::Folder { .. } | Row::UserFolder { .. } => rows[at].cursor(),
            Row::Sound { .. } if open => return,
            Row::Sound { depth, .. } => {
                let parent = rows[..at].iter().rev().find(|row| {
                    matches!(
                        row,
                        Row::Folder { depth: above, .. } | Row::UserFolder { depth: above, .. }
                            if above < depth
                    )
                });
                let Some(parent) = parent else {
                    return;
                };
                parent.cursor()
            }
        };
        drop(rows);
        self.browser.set_open(&folder, open);
        self.browser.cursor = Some(folder);
    }
}

fn list_id() -> widget::Id {
    widget::Id::new("library-list")
}

fn new_folder_id() -> widget::Id {
    widget::Id::new("new-library-folder")
}

fn send(message: BrowserMessage) -> Message {
    Message::Browser(message)
}

pub fn view(app: &App) -> Element<'_, Message> {
    let browser = &app.browser;
    // The name field sits in the header's own column, so that closing it does not hand its
    // focus to the search field that would move into its place.
    let mut top = column![header(browser)].spacing(GAP);
    if let Some(name) = &browser.new_folder {
        let field = text_input("Folder name, then Enter", name)
            .id(new_folder_id())
            .on_input(|text| send(BrowserMessage::NewFolderName(text)))
            .on_submit(send(BrowserMessage::CreateFolder))
            .size(theme::BODY_SIZE)
            .padding([5, 8]);
        top = top.push(field);
    }
    let mut panel = column![top].spacing(GAP).height(Length::Fill);

    if browser.library.kits.is_empty() {
        let looked = browser
            .dir
            .clone()
            .or_else(|| library_search_dirs().into_iter().next())
            .unwrap_or_default();
        panel = panel
            .push(theme::body("No sounds found"))
            .push(theme::label(format!("Looked in {}", looked.display())));
    }
    if !browser.library.kits.is_empty() || browser.user.is_some() {
        let search = text_input("Search sounds", &browser.search)
            .on_input(|text| send(BrowserMessage::Search(text)))
            .size(theme::BODY_SIZE)
            .padding([5, 8]);
        panel = panel
            .push(search)
            .push(chip_row(browser))
            .push(list(browser));
    }
    if let Some((name, sample)) = &browser.loaded {
        panel = panel.push(footer(browser, name, sample));
    }

    let content = container(panel)
        .padding(PADDING)
        .width(app.browser_width() - 1.0)
        .height(Length::Fill);
    let panel = container(row![content, theme::rule_vertical()])
        .height(Length::Fill)
        .style(theme::zone(theme::PANEL));
    stack![panel, resize_handle(browser)].into()
}

/// The panel's name, and the buttons that add to the user's library.
fn header(browser: &Browser) -> Element<'_, Message> {
    let mut header = row![theme::heading("Library"), Space::new().width(Length::Fill)]
        .align_y(Alignment::Center);
    if browser.user.is_some() {
        let buttons = [
            (Icon::FolderPlus, "New folder", BrowserMessage::NewFolder),
            (Icon::FilePlus, "Add files", BrowserMessage::ChooseFiles),
            (
                Icon::FolderInput,
                "Add folder",
                BrowserMessage::ChooseFolders,
            ),
        ];
        for (icon, hint, message) in buttons {
            let button = theme::icon_button(icon, theme::flat_button(false), Some(send(message)));
            let hint = container(theme::small(hint))
                .padding(6)
                .style(theme::card(theme::RAISED, 6.0));
            header = header.push(tooltip(button, hint, tooltip::Position::Bottom));
        }
    }
    header.into()
}

const HANDLE_WIDTH: f32 = 8.0;
const HANDLE_LINE: f32 = 2.0;

/// The strip over the panel's right edge that resizes it, with a line while the pointer is on
/// it.
fn resize_handle(browser: &Browser) -> Element<'_, Message> {
    let color = if browser.resize.is_some() || browser.resize_hover {
        theme::TEXT_MUTED
    } else {
        iced::Color::TRANSPARENT
    };
    let line = container(Space::new())
        .width(HANDLE_LINE)
        .height(Length::Fill)
        .style(theme::zone(color));
    let handle = mouse_area(container(line).align_right(HANDLE_WIDTH))
        .on_enter(send(BrowserMessage::ResizeHover(true)))
        .on_exit(send(BrowserMessage::ResizeHover(false)))
        .on_press(send(BrowserMessage::ResizeStart))
        .on_double_click(send(BrowserMessage::ResizeReset))
        .interaction(mouse::Interaction::ResizingHorizontally);
    row![Space::new().width(Length::Fill), handle]
        .height(Length::Fill)
        .into()
}

fn chip_row(browser: &Browser) -> Element<'_, Message> {
    let chip = |name: &str, value: Option<String>| -> Element<'_, Message> {
        let active = browser.chip == value;
        button(theme::body(name.to_owned()).size(theme::LABEL_SIZE))
            .padding([3, 8])
            .style(theme::chip(active))
            .on_press(send(BrowserMessage::Chip(value)))
            .into()
    };
    let categories = chips(&browser.library)
        .into_iter()
        .map(|name| chip(name, Some(name.to_owned())));
    row(std::iter::once(chip("All", None)).chain(categories))
        .spacing(4)
        .wrap()
        .into()
}

fn list(browser: &Browser) -> Element<'_, Message> {
    let found = browser.rows();
    let mut lines = column![].padding(iced::padding::right(theme::SCROLLBAR_ROOM));
    if found.is_empty() && !browser.search.trim().is_empty() {
        lines = lines.push(theme::label(format!(
            "No sound matches \u{201c}{}\u{201d}.",
            browser.search
        )));
    }
    for found_row in found {
        let selected = browser.cursor.as_ref() == Some(&found_row.cursor());
        let hovered = browser.drag.hovers(&found_row.cursor());
        lines = lines.push(line(found_row, selected, hovered));
    }
    scrollable(lines).id(list_id()).height(Length::Fill).into()
}

fn line<'a>(found: Row<'a>, selected: bool, hovered: bool) -> Element<'a, Message> {
    let cursor = found.cursor();
    let sound = matches!(cursor, Cursor::Sound(_));
    let (content, depth) = match found {
        Row::Folder {
            name, depth, open, ..
        }
        | Row::UserFolder {
            name, depth, open, ..
        } => {
            let arrow = if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let content = row![
                theme::icon(arrow).size(theme::SMALL_GLYPH_SIZE),
                clipped(theme::body(name))
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            (content, depth)
        }
        Row::Sound { sound, kit, depth } => {
            let content = row![clipped(theme::body(sound.name.as_str()))]
                .push(kit.map(theme::small))
                .spacing(6)
                .align_y(Alignment::Center);
            (content, depth)
        }
    };
    // Not a button: a drag starts on the press, which a button neither reports nor lets past.
    let face = container(content)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .align_y(Alignment::Center)
        .padding(iced::Padding {
            left: 6.0 + f32::from(depth) * INDENT,
            right: 6.0,
            ..iced::Padding::ZERO
        })
        .style(theme::flat_row(selected, hovered));
    let drag = |message| Message::Drag(message);
    let mut area = mouse_area(face)
        .interaction(mouse::Interaction::Pointer)
        .on_press(drag(DragMessage::Press(cursor.clone())))
        .on_enter(drag(DragMessage::RowEnter(cursor.clone())))
        .on_exit(drag(DragMessage::RowExit(cursor)));
    if sound {
        area = area.on_double_click(send(BrowserMessage::Use));
    }
    area.into()
}

fn footer<'a>(browser: &'a Browser, name: &'a str, sample: &'a Sample) -> Element<'a, Message> {
    let title = row![
        clipped(theme::body(name)),
        theme::small(format!("{:.2} s", sample.seconds())),
    ]
    .spacing(GAP)
    .align_y(Alignment::Center);
    let waveform = Canvas::new(Waveform {
        peaks: sample.peaks().into(),
        played: (0.0, 1.0),
    })
    .width(Length::Fill)
    .height(WAVEFORM_HEIGHT);

    let dot_color = if browser.preview_on {
        theme::PLAY
    } else {
        theme::TEXT_MUTED
    };
    let dot = container(Space::new())
        .width(6)
        .height(6)
        .style(theme::rounded(dot_color, 3.0));
    let toggle = button(
        row![dot, theme::body("Preview").size(theme::LABEL_SIZE)]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .padding([4, 8])
    .style(theme::flat_button(browser.preview_on))
    .on_press(send(BrowserMessage::TogglePreview));
    let volume = slider(
        VOLUME_RANGE_DB.0..=VOLUME_RANGE_DB.1,
        browser.volume_db,
        |db| send(BrowserMessage::Volume(db)),
    )
    .step(0.5_f32)
    .on_release(send(BrowserMessage::VolumeReleased))
    .style(theme::thin_slider(theme::RAISED))
    .width(Length::Fill);

    column![
        theme::rule_horizontal(),
        title,
        waveform,
        row![toggle, volume]
            .spacing(PADDING)
            .align_y(Alignment::Center),
    ]
    .spacing(GAP)
    .into()
}

/// The name of the sound in the footer, for tests.
#[cfg(test)]
pub(crate) fn loaded_name(browser: &Browser) -> Option<&str> {
    browser.loaded.as_ref().map(|(name, _)| name.as_str())
}

/// A kit of empty files for tests: two kicks and a snare.
#[cfg(test)]
pub(crate) fn test_library(root: &Path) -> Library {
    for file in [
        "Rusty/Kicks/Kick (hard)",
        "Rusty/Kicks/Kick (soft)",
        "Rusty/Snares/Snare",
    ] {
        let path = root.join(file).with_extension("wav");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        writer.write_sample(1_000_i16).unwrap();
        writer.finalize().unwrap();
    }
    scan_library(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(browser: &Browser) -> Vec<String> {
        browser
            .rows()
            .iter()
            .map(|row| match row {
                Row::Folder { name, open, .. } | Row::UserFolder { name, open, .. } => {
                    format!("{}{name}", if *open { '-' } else { '+' })
                }
                Row::Sound { sound, .. } => sound.name.clone(),
            })
            .collect()
    }

    fn browser() -> (tempfile::TempDir, Browser) {
        let dir = tempfile::tempdir().unwrap();
        let mut browser = Browser::default();
        browser.set_library(test_library(dir.path()));
        (dir, browser)
    }

    #[test]
    fn the_first_kit_and_category_start_open() {
        let (_dir, browser) = browser();
        assert_eq!(
            names(&browser),
            ["-Rusty", "-Kicks", "Kick (hard)", "Kick (soft)", "+Snares"]
        );
    }

    #[test]
    fn a_search_lists_the_matches_flat_and_a_chip_keeps_one_category() {
        let (_dir, mut browser) = browser();

        browser.search = "rusty SOFT".to_owned();
        assert_eq!(names(&browser), ["Kick (soft)"]);

        browser.chip = Some("Snares".to_owned());
        assert!(names(&browser).is_empty());

        browser.search.clear();
        assert_eq!(names(&browser), ["-Rusty", "Snare"]);
        assert_eq!(chips(&browser.library), ["Kicks", "Snares"]);
    }

    #[test]
    fn the_users_folders_follow_the_kits_and_take_what_is_added() {
        let (dir, mut browser) = browser();
        let root = dir.path().join("mine");
        std::fs::create_dir_all(root.join("Claps")).unwrap();
        std::fs::write(root.join("Claps/Clap.wav"), b"").unwrap();
        browser.set_user_dir(&root);
        browser.open_folders.clear();

        assert_eq!(names(&browser), ["+Rusty", "-My Library", "+Claps"]);
        assert_eq!(browser.destination(), Some(root.clone()));

        browser.set_open(&Cursor::UserFolder(root.join("Claps")), true);
        browser.cursor = Some(Cursor::Sound(root.join("Claps/Clap.wav")));
        assert_eq!(names(&browser), ["+Rusty", "-My Library", "-Claps", "Clap"]);
        assert_eq!(browser.destination(), Some(root.join("Claps")));

        // A sound of a kit that ships with the app is never a place to write to.
        browser.cursor = Some(Cursor::Sound(dir.path().join("Rusty/Snares/Snare.wav")));
        assert_eq!(browser.destination(), Some(root));

        browser.search = "clap".to_owned();
        assert_eq!(names(&browser), ["Clap"]);
    }
}
