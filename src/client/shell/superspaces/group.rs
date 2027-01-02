//! The groups that a person makes in the window (fork issue 706): a form with the
//! folders where agents work now, and the question before a group goes. A group is a
//! superspace in `superspaces.toml`; see [`crate::config::change_superspace_groups`].

use super::super::move_picker::{list_chord, matches_query, Chord};
use super::panes::Choice;
use super::*;
use crate::config::{change_superspace_groups, check_superspace_folder, GroupChange};
use crossterm::event::{KeyEventKind, MouseButton, MouseEvent, MouseEventKind};

// The overlay keeps this whole value in a box, so the large form costs nothing where it is
// moved, and a second box inside would only add a step.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(in crate::client::shell) enum GroupOverlay {
    Form(GroupForm),
    Remove {
        name: String,
        /// Why it is still there.
        wrong: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::client::shell) enum Field {
    #[default]
    Folders,
    Name,
}

/// What a group can hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum Part {
    /// As the configuration has it: from `/` or `~/` on.
    Folder(String),
    /// The name of a machine.
    Machine(String),
}

/// A row of the form that can be ticked.
#[derive(Clone, Debug)]
pub(in crate::client::shell) struct Offer {
    part: Part,
    /// What the row says.
    pub(in crate::client::shell) title: String,
    /// How many agents work there now.
    pub(in crate::client::shell) agents: usize,
    /// The machines of these agents.
    pub(in crate::client::shell) on: Vec<String>,
}

/// A row that shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum Row {
    /// The place in `offers`.
    Offer(usize),
    /// The folder that is typed, which is not among them.
    Typed,
}

/// What Enter does now, as the button says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::client::shell) enum Accept {
    Tick,
    Next,
    Save,
}

#[derive(Debug, Default)]
pub(in crate::client::shell) struct GroupForm {
    /// The name of the group that is changed. `None` makes a new one.
    pub(in crate::client::shell) of: Option<String>,
    /// Filters the rows, or is a folder to add.
    pub(in crate::client::shell) search: TextEditor,
    pub(in crate::client::shell) name: TextEditor,
    pub(in crate::client::shell) focus: Field,
    pub(in crate::client::shell) offers: Vec<Offer>,
    /// In the order they were ticked. Each of them has an offer.
    ticked: Vec<Part>,
    /// What the changed group leaves out. The form does not show it.
    not: SuperspaceRules,
    /// `None` until the person moved: then it is the first row.
    selected: Option<Part>,
    /// The first row when the selection was last moved.
    pub(in crate::client::shell) scroll: usize,
    /// How many agents the ticked parts hold on each machine.
    pub(in crate::client::shell) held: Vec<(String, usize)>,
    /// The names that another line of the header has.
    taken: Vec<String>,
    pub(in crate::client::shell) wrong: Option<String>,
}

/// Where the last draw put it. The buttons are those of every dialog.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct GroupFormHits {
    pub(in crate::client::shell) search: Rect,
    pub(in crate::client::shell) name: Rect,
    pub(in crate::client::shell) rows: Vec<(Rect, Row)>,
    /// The place of the first row that shows.
    pub(in crate::client::shell) start: usize,
}

impl Part {
    /// Whether both are the same place, however they are written.
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Folder(own), Self::Folder(other)) => {
                let (own, other) = (Folder::new(own), Folder::new(other));
                own.home == other.home && own.parts == other.parts
            }
            (Self::Machine(own), Self::Machine(other)) => own.eq_ignore_ascii_case(other),
            _ => false,
        }
    }
}

impl Offer {
    /// The row of a folder that is not offered yet.
    pub(in crate::client::shell) fn typed(folder: String) -> Self {
        Self {
            title: folder.clone(),
            part: Part::Folder(folder),
            agents: 0,
            on: Vec::new(),
        }
    }
}

impl GroupForm {
    pub(in crate::client::shell) fn is_ticked(&self, offer: &Offer) -> bool {
        self.ticked.iter().any(|part| part.is(&offer.part))
    }

    pub(in crate::client::shell) fn ticks(&self) -> usize {
        self.ticked.len()
    }

    /// The folder that is typed, as the group will have it.
    pub(in crate::client::shell) fn typed(&self) -> Option<String> {
        let text = self.search.trim();
        let drive = matches!(text.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        if !(drive || text.starts_with(['/', '~', '\\'])) {
            return None;
        }
        let text = text.trim_end_matches(['/', '\\']);
        let text = if text.is_empty() { "/" } else { text };
        Some(below_own_home(text).unwrap_or_else(|| text.to_owned()))
    }

    /// The rows that show: the offers that match, and then what is typed.
    pub(in crate::client::shell) fn rows(&self) -> Vec<Row> {
        let typed = self.typed();
        let query = typed.as_deref().unwrap_or(self.search.trim());
        let offers = self.offers.iter().enumerate();
        let offers = offers.filter(|(_, offer)| matches_query(&offer.title, query));
        let typed = typed.as_ref().filter(|typed| {
            let typed = Part::Folder(typed.to_string());
            !self.offers.iter().any(|offer| offer.part.is(&typed))
        });
        let rows = offers.map(|(at, _)| Row::Offer(at));
        rows.chain(typed.map(|_| Row::Typed)).collect()
    }

    fn part_of(&self, row: Row) -> Option<Part> {
        match row {
            Row::Offer(at) => Some(self.offers.get(at)?.part.clone()),
            Row::Typed => self.typed().map(Part::Folder),
        }
    }

    /// The place of the selected row in `rows`.
    pub(in crate::client::shell) fn at(&self, rows: &[Row]) -> usize {
        let selected = self.selected.as_ref();
        let is = |row: &Row, part| self.part_of(*row).is_some_and(|own| own.is(part));
        let at = selected.and_then(|part| rows.iter().position(|row| is(row, part)));
        at.unwrap_or(0)
    }

    fn selected_row(&self) -> Option<Row> {
        let rows = self.rows();
        rows.get(self.at(&rows)).copied()
    }

    /// Whether a blank ticks the selected row now.
    fn can_tick(&self) -> bool {
        let offer = matches!(self.selected_row(), Some(Row::Offer(_)));
        offer && (self.search.is_empty() || self.selected.is_some())
    }

    pub(in crate::client::shell) fn accept(&self) -> Accept {
        let searching = !self.search.trim().is_empty();
        match self.focus {
            Field::Name => Accept::Save,
            Field::Folders if searching || self.ticked.is_empty() => Accept::Tick,
            Field::Folders => Accept::Next,
        }
    }

    /// What an empty name stands for: the first folder, or machine, and a number when
    /// another line has that name.
    pub(in crate::client::shell) fn default_name(&self) -> Option<String> {
        let name = match self.ticked.first()? {
            Part::Folder(folder) => parts(folder).last().unwrap_or("root"),
            Part::Machine(machine) => machine,
        };
        let name = if name == "~" { "home" } else { name };
        let numbered = (2..).map(|number| format!("{name} {number}"));
        let mut names = std::iter::once(name.to_owned()).chain(numbered);
        names.find(|name| !self.is_taken(name))
    }

    fn is_taken(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.taken.iter().any(|taken| taken.to_lowercase() == name)
    }

    fn rules(&self) -> SuperspaceRules {
        let mut rules = SuperspaceRules::default();
        for part in &self.ticked {
            match part {
                Part::Folder(folder) => rules.folder.push(folder.clone()),
                Part::Machine(machine) => rules.machine.push(machine.clone()),
            }
        }
        rules
    }

    fn go_to(&mut self, field: Field) {
        self.focus = field;
        self.wrong = None;
    }

    fn toggle(&mut self, at: usize) {
        let part = self.offers[at].part.clone();
        let before = self.ticked.len();
        self.ticked.retain(|ticked| !ticked.is(&part));
        if self.ticked.len() == before {
            self.ticked.push(part.clone());
        }
        self.selected = Some(part);
        self.wrong = None;
    }

    /// Offers `offer`, which was typed, and ticks it.
    fn add(&mut self, offer: Offer) {
        self.offers.insert(0, offer);
        self.toggle(0);
        self.search.clear();
    }

    /// Ticks an offer. One that is ticked stays so: Enter is no way to lose it.
    fn tick(&mut self, at: usize) {
        if self.is_ticked(&self.offers[at]) {
            self.selected = Some(self.offers[at].part.clone());
        } else {
            self.toggle(at);
        }
        self.search.clear();
    }

    fn step(&mut self, chord: Chord, visible: usize) {
        let rows = self.rows();
        let at = chord.target(self.at(&rows), visible, rows.len());
        self.selected = rows.get(at).and_then(|row| self.part_of(*row));
    }
}

/// `path` below the home folder of this user, as `~/…`.
fn below_own_home(path: &str) -> Option<String> {
    let home = crate::config::home_env()?.into_string().ok()?;
    let (home, path) = (Folder::new(&home), Path::new(path));
    let inside = !home.parts.is_empty() && home.holds(&path);
    inside.then(|| home_text(&path.parts[home.parts.len()..]))
}

fn home_text(rest: &[&str]) -> String {
    let rest = rest.iter().map(|part| format!("/{part}"));
    std::iter::once("~".to_owned()).chain(rest).collect()
}

/// `path` as a rule that holds it on every machine. `None` for a home folder or the
/// whole disk, which hold almost everything.
fn offered(path: &Path<'_>, own: bool) -> Option<String> {
    let absolute = match path.parts.as_slice() {
        [] => return None,
        [drive, rest @ ..] if drive.ends_with(':') => {
            let rest = rest.iter().map(|part| format!("/{part}"));
            std::iter::once((*drive).to_owned()).chain(rest).collect()
        }
        parts => parts
            .iter()
            .map(|part| format!("/{part}"))
            .collect::<String>(),
    };
    let home = path.in_home().map(home_text);
    let home = home.or_else(|| below_own_home(&absolute).filter(|_| own));
    let text = home.unwrap_or(absolute);
    (text != "~" && check_superspace_folder(&text).is_ok()).then_some(text)
}

impl Superspaces {
    /// Takes the groups of the file at `path`, and returns what is wrong with it.
    pub(in crate::client::shell) fn load_groups(
        &mut self,
        path: std::path::PathBuf,
    ) -> Vec<String> {
        self.groups_path = Some(path);
        self.reload_groups()
    }

    /// The same for the file as it is now. A damaged one leaves the groups as they are.
    pub(in crate::client::shell) fn reload_groups(&mut self) -> Vec<String> {
        let Some(path) = self.groups_path.as_deref() else {
            return Vec::new();
        };
        let (groups, mut problems) = crate::config::load_superspace_groups(path);
        if problems.is_empty() || !groups.is_empty() {
            self.groups = groups;
        }
        let same = crate::config::groups_with_a_taken_name(&self.written, &self.groups);
        problems.extend(same);
        // Nobody misses them while there are no superspaces.
        problems.retain(|_| self.on);
        problems
    }

    /// Whether the line of `name` is a group that this window can change.
    pub(super) fn is_group(&self, name: &str) -> bool {
        let line = self.list.iter().find(|line| line.name == name);
        line.is_some_and(|line| line.origin == Origin::Group)
    }

    pub(super) fn no_such_machine(&self, place: Option<usize>) -> bool {
        place.is_some_and(|place| self.list[place].no_such_machine)
    }

    /// The names that a group cannot have.
    fn taken_names(&self, except: Option<&str>, labels: &[&str]) -> Vec<String> {
        let groups = self.groups.readable().map(|group| group.name.as_str());
        let groups = groups.filter(|name| Some(*name) != except);
        let written = self.written.readable().map(|table| table.name.as_str());
        let host = self.host.as_deref();
        [ALL_SUPERSPACE, LOCAL_LABEL]
            .into_iter()
            .chain(groups)
            .chain(written)
            .chain(labels.iter().copied())
            .chain(host)
            .map(str::to_owned)
            .chain(host.map(local_title))
            .collect()
    }

    /// The machine `label` as its line in the header calls it.
    fn machine_title(&self, label: &str) -> String {
        let host = self.host.as_deref().filter(|_| label == LOCAL_LABEL);
        host.map_or_else(|| label.to_owned(), local_title)
    }
}

impl ClientShellState {
    fn group_form_mut(&mut self) -> Option<&mut GroupForm> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::Group(overlay)) => match &mut **overlay {
                GroupOverlay::Form(form) => Some(form),
                GroupOverlay::Remove { .. } => None,
            },
            _ => None,
        }
    }

    /// The machines of this window.
    fn machine_labels(&self) -> Vec<&str> {
        let machines = self.endpoints.iter();
        let machines = machines.filter(|machine| machine.status != ClientEndpointStatus::Disabled);
        machines.map(|machine| machine.label.as_str()).collect()
    }

    /// The machines that have agents to list.
    fn machines_that_answered(&self) -> Vec<(&str, &ClientShellSnapshot)> {
        let machines = self.endpoints.iter();
        let machines = machines.filter(|machine| machine.status != ClientEndpointStatus::Disabled);
        machines
            .filter_map(|machine| Some((machine.label.as_str(), machine.listed_snapshot()?)))
            .collect()
    }

    /// The row of `part`, with who works there now.
    fn group_offer(&self, part: Part) -> Offer {
        let superspaces = &self.config.superspaces;
        let labels = self.machine_labels();
        let host = superspaces.host.as_deref();
        let mut rules = SuperspaceRules::default();
        let title = match &part {
            Part::Folder(folder) => {
                rules.folder.push(folder.clone());
                folder.clone()
            }
            Part::Machine(name) => {
                rules.machine.push(name.clone());
                let label = label_of(name, &labels, host);
                format!("everything on {}", superspaces.machine_title(label))
            }
        };
        let held = self.held_by_rules(&rules, &SuperspaceRules::default());
        Offer {
            part,
            title,
            agents: held.iter().map(|(_, agents)| agents).sum(),
            on: held.into_iter().map(|(machine, _)| machine).collect(),
        }
    }

    /// How many agents `rules` hold on each machine that has some.
    fn held_by_rules(
        &self,
        rules: &SuperspaceRules,
        not: &SuperspaceRules,
    ) -> Vec<(String, usize)> {
        let superspaces = &self.config.superspaces;
        let labels = self.machine_labels();
        let host = superspaces.host.as_deref();
        let [rules, not] = [rules, not].map(|rules| Rules::from_config(rules, &labels, host));
        let machines = self.machines_that_answered().into_iter();
        let counts = machines.map(|(label, snapshot)| {
            let agents = agent_places(label, snapshot);
            let agents = agents.filter(|(_, place)| rules.take(place) && !not.take(place));
            (superspaces.machine_title(label), agents.count())
        });
        counts.filter(|(_, agents)| *agents > 0).collect()
    }

    /// What a group can hold: the parts it has, the folders where agents work now, those
    /// with the most agents first, and the machines when there are several.
    fn group_offers(&self, has: &[Part]) -> Vec<Offer> {
        let has = has.iter().cloned();
        let mut offers = has.map(|part| self.group_offer(part)).collect::<Vec<_>>();
        let mut folders = Vec::<Offer>::new();
        for (label, snapshot) in self.machines_that_answered() {
            let own = label == LOCAL_LABEL;
            for (_, place) in agent_places(label, snapshot) {
                let mut repositories = place.repositories;
                for path in &mut repositories {
                    path.parts.pop_if(|last| *last == ".git");
                }
                // Inside the repository, both can be meant. A worktree elsewhere goes with it.
                let folder = place.folder.filter(|folder| {
                    let inside = |of: &Path<'_>| folder.parts.starts_with(&of.parts);
                    repositories.is_empty() || repositories.iter().any(inside)
                });
                for path in repositories.iter().chain(&folder) {
                    let Some(folder) = offered(path, own).map(Part::Folder) else {
                        continue;
                    };
                    let mut known = offers.iter().chain(&folders);
                    if !known.any(|offer| offer.part.is(&folder)) {
                        folders.push(self.group_offer(folder));
                    }
                }
            }
        }
        folders.sort_by(|a, b| b.agents.cmp(&a.agents).then_with(|| a.title.cmp(&b.title)));
        offers.append(&mut folders);
        let labels = self.machine_labels();
        if labels.len() > 1 {
            let host = self.config.superspaces.host.as_deref();
            for label in &labels {
                let known = |offer: &Offer| match &offer.part {
                    Part::Machine(name) => {
                        label_of(name, &labels, host).eq_ignore_ascii_case(label)
                    }
                    Part::Folder(_) => false,
                };
                if !offers.iter().any(known) {
                    offers.push(self.group_offer(Part::Machine((*label).to_owned())));
                }
            }
        }
        offers
    }

    /// Works out what the ticked parts hold together.
    fn count_group(&mut self) {
        let form = self.group_form_mut();
        let Some((rules, not)) = form.map(|form| (form.rules(), form.not.clone())) else {
            return;
        };
        let held = self.held_by_rules(&rules, &not);
        if let Some(form) = self.group_form_mut() {
            form.held = held;
        }
    }

    /// A tick with Enter, or with `toggle` a click or a blank, which also takes one away.
    fn tick_group_row(&mut self, row: Option<Row>, toggle: bool) {
        let typed = match row {
            Some(Row::Typed) => self.group_form_mut().and_then(|form| form.typed()),
            _ => None,
        };
        let offer = typed.map(|folder| match check_superspace_folder(&folder) {
            Ok(()) => Ok(self.group_offer(Part::Folder(folder))),
            Err(problem) => Err(format!("`{folder}`{problem}")),
        });
        let Some(form) = self.group_form_mut() else {
            return;
        };
        form.wrong = None;
        match (row, offer) {
            (_, Some(Ok(offer))) => form.add(offer),
            (_, Some(Err(problem))) => form.wrong = Some(problem),
            (Some(Row::Offer(at)), None) if toggle => form.toggle(at),
            (Some(Row::Offer(at)), None) => form.tick(at),
            _ if form.search.trim().is_empty() => {
                form.wrong = Some("type a folder that starts with / or ~/".into());
            }
            _ => form.wrong = Some("no folder has that. A new one starts with / or ~/".into()),
        }
        self.count_group();
    }

    fn open_group_form(&mut self, form: GroupForm, outcome: &mut ClientShellInput) {
        if matches!(
            self.mode,
            ClientShellMode::Prefix | ClientShellMode::Navigate | ClientShellMode::Resize
        ) {
            self.close_pane_labels();
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        }
        let overlay = Box::new(GroupOverlay::Form(form));
        self.overlay = Some(ClientShellOverlay::Group(overlay));
        self.count_group();
        outcome.repaint = true;
    }

    pub(in crate::client::shell) fn open_new_group(
        &mut self,
        name: &str,
        outcome: &mut ClientShellInput,
    ) {
        if !self.config.superspaces.on {
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                "superspaces",
                "No superspaces",
                "A group is a superspace. Set ui.superspaces to true to use them.",
            );
            return;
        }
        // Another window can have made one.
        self.config.superspaces.reload_groups();
        self.refresh_superspaces();
        let form = GroupForm {
            name: TextEditor::from(name),
            offers: self.group_offers(&[]),
            taken: self.names_taken(None),
            ..GroupForm::default()
        };
        self.open_group_form(form, outcome);
    }

    pub(in crate::client::shell) fn open_edit_group(
        &mut self,
        choice: Choice,
        outcome: &mut ClientShellInput,
    ) {
        let Some(name) = choice else { return };
        self.config.superspaces.reload_groups();
        self.refresh_superspaces();
        let groups = &self.config.superspaces.groups;
        let group = groups.readable().find(|group| group.name == name).cloned();
        let Some(group) = group else {
            // It went in another window.
            outcome.repaint = true;
            return;
        };
        let folders = group.rules.folder.into_iter().map(Part::Folder);
        let machines = group.rules.machine.into_iter().map(Part::Machine);
        let ticked = folders.chain(machines).collect::<Vec<_>>();
        let form = GroupForm {
            name: TextEditor::from(name.as_str()),
            offers: self.group_offers(&ticked),
            taken: self.names_taken(Some(&name)),
            of: Some(name),
            ticked,
            not: group.not,
            ..GroupForm::default()
        };
        self.open_group_form(form, outcome);
    }

    pub(in crate::client::shell) fn open_remove_group(
        &mut self,
        choice: Choice,
        outcome: &mut ClientShellInput,
    ) {
        let Some(name) = choice else { return };
        let overlay = Box::new(GroupOverlay::Remove { name, wrong: None });
        self.overlay = Some(ClientShellOverlay::Group(overlay));
        outcome.repaint = true;
    }

    /// The menu of the one button that stands for two.
    pub(in crate::client::shell) fn open_add_menu(
        &mut self,
        (x, y): (u16, u16),
        outcome: &mut ClientShellInput,
    ) {
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Add,
            x,
            y: y + 1,
            highlighted: 0,
        }));
        outcome.repaint = true;
    }

    fn names_taken(&self, except: Option<&str>) -> Vec<String> {
        let labels = self.endpoints.iter().map(|machine| machine.label.as_str());
        let labels = labels.collect::<Vec<_>>();
        self.config.superspaces.taken_names(except, &labels)
    }

    /// What Enter and the first button do.
    fn accept_group(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let Some(ClientShellOverlay::Group(overlay)) = self.overlay.as_mut() else {
            return;
        };
        match &mut **overlay {
            GroupOverlay::Remove { name, .. } => {
                let name = name.clone();
                self.remove_group(name, outcome);
            }
            GroupOverlay::Form(form) => match form.accept() {
                Accept::Tick => {
                    let row = form.selected_row();
                    self.tick_group_row(row, false);
                }
                Accept::Next => form.go_to(Field::Name),
                Accept::Save => self.save_group(outcome),
            },
        }
    }

    /// Writes the change to the file and takes what it has then.
    fn change_groups(&mut self, change: &GroupChange<'_>) -> Result<(), String> {
        let superspaces = &mut self.config.superspaces;
        let path = superspaces.groups_path.as_deref();
        let path = path.ok_or("this window has no place for groups")?;
        superspaces.groups = change_superspace_groups(path, change)?;
        Ok(())
    }

    fn save_group(&mut self, outcome: &mut ClientShellInput) {
        let Some(form) = self.group_form_mut() else {
            return;
        };
        let rules = form.rules();
        if form.ticked.is_empty() {
            form.go_to(Field::Folders);
            form.wrong = Some("tick a folder first".into());
            return;
        }
        let name = match form.name.trim() {
            "" => form.default_name(),
            name => Some(name.to_owned()),
        };
        let name = name.unwrap_or_default();
        if form.of.as_ref() != Some(&name) && form.is_taken(&name) {
            form.wrong = Some(format!("`{name}` is the name of another line"));
            return;
        }
        let of = form.of.clone();
        let change = match &of {
            Some(of) => GroupChange::Set {
                of,
                name: &name,
                rules: &rules,
            },
            None => GroupChange::Add {
                name: &name,
                rules: &rules,
            },
        };
        if let Err(problem) = self.change_groups(&change) {
            if let Some(form) = self.group_form_mut() {
                form.wrong = Some(problem);
            }
            return;
        }
        self.overlay = None;
        if let Some(of) = &of {
            self.rename_superspace(of, &name);
        }
        self.refresh_superspaces();
        let place = self.config.superspaces.place_of(&Some(name));
        match place {
            // The person sees at once what it holds.
            Some(place) if of.is_none() => self.go_to_superspace(place, outcome),
            _ => self.persist_chrome_preferences(outcome),
        }
    }

    /// The choice, the look and the last pane go by the name.
    fn rename_superspace(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        let superspaces = &mut self.config.superspaces;
        superspaces.looks.rename(old, new);
        superspaces.hidden_machines.rename(old, new);
        if superspaces.chosen.as_deref() == Some(old) {
            superspaces.chosen = Some(new.to_owned());
        }
        self.superspace_panes.rename(old, new);
    }

    fn remove_group(&mut self, name: String, outcome: &mut ClientShellInput) {
        if let Err(problem) = self.change_groups(&GroupChange::Remove(&name)) {
            let wrong = Some(problem);
            let overlay = Box::new(GroupOverlay::Remove { name, wrong });
            self.overlay = Some(ClientShellOverlay::Group(overlay));
            return;
        }
        self.overlay = None;
        let superspaces = &mut self.config.superspaces;
        // Another group with this name starts anew.
        superspaces.looks.forget(&name);
        superspaces.hidden_machines.forget(&name);
        let chosen = superspaces.chosen.as_deref() == Some(name.as_str());
        self.superspace_panes.forget(&name);
        self.refresh_superspaces();
        if chosen {
            self.choose_superspace(None, outcome);
        } else {
            self.persist_chrome_preferences(outcome);
        }
    }

    pub(in crate::client::shell) fn insert_group_text(&mut self, text: &str) -> bool {
        if !matches!(self.overlay, Some(ClientShellOverlay::Group(_))) {
            return false;
        }
        if let Some(form) = self.group_form_mut() {
            let editor = match form.focus {
                Field::Folders => &mut form.search,
                Field::Name => &mut form.name,
            };
            if editor.insert(text) {
                form.selected = None;
                form.wrong = None;
            }
        }
        true
    }

    pub(in crate::client::shell) fn route_group_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        // The key that opened it, or went on to the name, can still be down.
        let held = key.kind == KeyEventKind::Repeat;
        let visible = self.hits.group_form.rows.len();
        let start = self.hits.group_form.start;
        match key.code {
            KeyCode::Enter if !held => return self.accept_group(outcome),
            KeyCode::Esc if !held => return self.leave_group(outcome),
            KeyCode::Enter | KeyCode::Esc => return,
            _ => {}
        }
        let Some(form) = self.group_form_mut() else {
            return;
        };
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        let bare = modifiers.is_empty();
        let in_list = form.focus == Field::Folders;
        match (code, list_chord(code, modifiers, true)) {
            // There are two fields, so forward and back is the same.
            (KeyCode::Tab | KeyCode::BackTab, _) if bare => form.go_to(match form.focus {
                Field::Folders => Field::Name,
                Field::Name => Field::Folders,
            }),
            // In a search a blank is text, until the person moved to a row.
            (KeyCode::Char(' '), _) if bare && in_list && form.can_tick() => {
                let row = form.selected_row();
                form.scroll = start;
                if !held {
                    self.tick_group_row(row, true);
                }
            }
            (KeyCode::Up, _) if bare && !in_list => form.go_to(Field::Folders),
            (KeyCode::Home | KeyCode::End, _) => {
                outcome.repaint |= form.edit(key);
                return;
            }
            (_, Some(chord)) if in_list => {
                form.scroll = start;
                form.step(chord, visible);
            }
            _ => {
                outcome.repaint |= form.edit(key);
                return;
            }
        }
        outcome.repaint = true;
    }

    /// What Esc and the second button do: out of a search, and out of the form.
    fn leave_group(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if let Some(form) = self.group_form_mut() {
            if form.focus == Field::Folders && !form.search.is_empty() {
                form.search.clear();
                form.selected = None;
                form.wrong = None;
                return;
            }
        }
        self.overlay = None;
    }

    pub(in crate::client::shell) fn route_group_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        let point = (mouse.column, mouse.row);
        let on = |rect: Rect| contains(rect, point);
        let hits = &self.hits.group_form;
        let mut rows = hits.rows.iter();
        let row = rows.find(|(rect, _)| on(*rect)).map(|(_, row)| *row);
        let (visible, start) = (hits.rows.len(), hits.start);
        let field = if on(hits.name) {
            Some(Field::Name)
        } else {
            on(hits.search).then_some(Field::Folders)
        };
        let (primary, cancel) = (self.hits.overlay_primary, self.hits.overlay_cancel);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if on(primary) {
                    return self.accept_group(outcome);
                }
                if on(cancel) {
                    self.overlay = None;
                    outcome.repaint = true;
                    return;
                }
                let Some(form) = self.group_form_mut() else {
                    return;
                };
                match (row, field) {
                    (Some(row), _) => {
                        form.go_to(Field::Folders);
                        form.scroll = start;
                        self.tick_group_row(Some(row), true);
                    }
                    (None, Some(field)) => form.go_to(field),
                    (None, None) => return,
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                let Some(form) = self.group_form_mut().filter(|_| row.is_some()) else {
                    return;
                };
                form.scroll = start;
                form.step(if up { Chord::Prev } else { Chord::Next }, visible);
            }
            _ => return,
        }
        outcome.repaint = true;
    }
}

impl GroupForm {
    /// Whether the key was one for the field.
    fn edit(&mut self, key: &crate::input::TerminalKey) -> bool {
        let editor = match self.focus {
            Field::Folders => &mut self.search,
            Field::Name => &mut self.name,
        };
        let Some(changed) = editor.handle_key(key) else {
            return false;
        };
        if changed {
            self.selected = None;
            self.wrong = None;
        }
        true
    }
}
