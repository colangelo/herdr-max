//! Superspaces: named filters over the spaces and agents of every machine (fork
//! issue 630, `ui.superspaces`).
//!
//! A superspace decides only what this window lists. It holds agents by rule: the
//! machine they run on, or the folder they work in. Nothing here starts, stops or
//! moves anything, and no server hears of it.
//!
//! A person makes groups in the window ([`group`]): they are superspaces in a file of
//! their own.
//!
//! [`Members`] says which superspaces hold what one machine sent. It is made when
//! that changes, and read by each draw and each key.

use super::endpoints::LOCAL_LABEL;
use super::*;
use crate::config::{SuperspaceConfig, SuperspaceRules, SuperspacesConfig, ALL_SUPERSPACE};
use crate::workspace::appearance::SpaceAppearance;
pub(super) use header::HeaderHits;

pub(super) mod group;
pub(super) mod header;
pub(super) mod look;
pub(super) mod panes;
pub(super) mod picker;

/// What the two lists say when the chosen superspace holds nothing now.
pub(super) const NO_SPACES: &str = " no spaces here";
pub(super) const NO_AGENTS: &str = " no agents here";

/// Where a superspace comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// A table of `config.toml`.
    Table,
    /// A person made it in the window.
    Group,
    /// Each machine has one.
    Machine,
}

/// A named filter.
#[derive(Clone, Debug)]
pub(super) struct Superspace {
    pub(super) name: String,
    origin: Origin,
    /// It names only machines that this window does not have.
    no_such_machine: bool,
    rules: Rules,
    not: Rules,
    /// `color` and `icon` of its table.
    look: SpaceAppearance,
    /// `hide_machine` of its table.
    hide_machine: bool,
}

/// The superspaces of this window.
#[derive(Clone, Debug, Default)]
pub(super) struct Superspaces {
    /// `ui.superspaces`.
    on: bool,
    written: SuperspacesConfig,
    /// The groups of `superspaces.toml`.
    groups: SuperspacesConfig,
    groups_path: Option<std::path::PathBuf>,
    /// `ui.superspace_machines`.
    machine_lines: bool,
    /// Every superspace but `all`, in the order they show.
    list: Vec<Superspace>,
    /// The name of the one that filters the lists. `None` is `all`. One that is not
    /// in the list now filters nothing and is chosen again when it is back.
    chosen: Option<String>,
    /// The header is only one line.
    folded: bool,
    /// The page of the header, when the person turned it.
    page: Option<usize>,
    /// The line of the last click and its time, for a double click.
    pub(super) last_click: Option<(Option<usize>, std::time::Instant)>,
    looks: look::Chosen<SpaceAppearance>,
    hidden_machines: look::Chosen<bool>,
    /// The host name of this machine, once its server said it.
    host: Option<String>,
}

/// What the next window gets from this one.
pub(super) struct Kept {
    pub(super) chosen: Option<String>,
    pub(super) folded: bool,
    pub(super) looks: look::Looks,
    pub(super) hidden_machines: look::HiddenMachines,
}

impl Superspaces {
    pub(super) fn from_config(config: &Config) -> Self {
        Self {
            on: config.ui.superspaces,
            written: config.superspaces.clone(),
            machine_lines: config.ui.superspace_machines,
            ..Self::default()
        }
    }

    /// Takes the tables of a configuration read again, and its setting unless that
    /// part of it is not valid.
    pub(super) fn apply_live_config(&mut self, config: &Config, ui: bool) {
        self.written = config.superspaces.clone();
        if ui {
            self.on = config.ui.superspaces;
            self.machine_lines = config.ui.superspace_machines;
        }
    }

    pub(super) fn is_on(&self) -> bool {
        self.on
    }

    /// Whether the name of this machine is news.
    pub(super) fn learn_host(&mut self, host: &str) -> bool {
        let news = self.host.as_deref() != Some(host);
        if news {
            self.host = Some(host.to_owned());
        }
        news
    }

    /// The choice of the window before this one.
    pub(super) fn restore(&mut self, kept: Kept) {
        self.chosen = kept.chosen;
        self.folded = kept.folded;
        self.looks = look::Chosen::restore(kept.looks);
        self.hidden_machines = look::Chosen::restore(kept.hidden_machines);
    }

    /// What [`restore`](Self::restore) takes. `stored` are the looks and the hidden
    /// machines that the file has now.
    pub(super) fn save_over(
        &mut self,
        stored: Option<(look::Looks, look::HiddenMachines)>,
    ) -> Kept {
        let (looks, hidden_machines) = stored.unzip();
        Kept {
            chosen: self.chosen.clone(),
            folded: self.folded,
            looks: self.looks.save_over(looks),
            hidden_machines: self.hidden_machines.save_over(hidden_machines),
        }
    }

    /// Makes the list for a window that knows the machines `labels`: the tables of the
    /// configuration, the groups, and each machine when there are several.
    pub(super) fn settle<'a>(&mut self, labels: impl Iterator<Item = &'a str>) {
        self.list.clear();
        if !self.on {
            return;
        }
        let mut machines = Vec::new();
        for label in labels {
            if !machines.contains(&label) {
                machines.push(label);
            }
        }
        let host = self.host.as_deref();
        let line = |config, origin| Superspace::from_config(config, origin, &machines, host);
        let tables = self.written.readable();
        let mut list = tables
            .map(|table| line(table, Origin::Table))
            .collect::<Vec<_>>();
        for group in self.groups.readable() {
            if !list.iter().any(|known| known.name == group.name) {
                list.push(line(group, Origin::Group));
            }
        }
        machines.retain(|label| !label.eq_ignore_ascii_case(ALL_SUPERSPACE));
        if self.machine_lines && machines.len() > 1 {
            for label in machines {
                let known = |known: &Superspace| known.name == label || known.is_the_line_of(label);
                if !list.iter().any(known) {
                    list.push(Superspace::of_machine(label));
                }
            }
        }
        self.list = list;
    }

    /// Every superspace but `all`. Empty when there is nothing to choose.
    pub(super) fn list(&self) -> &[Superspace] {
        &self.list
    }

    /// The superspaces for a window that is `narrow` or not. `None` when it lists
    /// everything and has no header.
    pub(super) fn shown(&self, narrow: bool) -> Option<&Self> {
        (!narrow && !self.list.is_empty()).then_some(self)
    }

    /// Whether the superspace at `place` is of machines and not only of folders. One
    /// of folders is a project, which has no machine of its own.
    pub(super) fn names_machines(&self, place: usize) -> bool {
        let superspace = self.list.get(place);
        superspace.is_some_and(|superspace| !superspace.rules.machines.is_empty())
    }

    /// The place in the list of the one that filters the lists. `None` is `all`.
    pub(super) fn chosen(&self) -> Option<usize> {
        let chosen = self.chosen.as_deref()?;
        let mut list = self.list.iter();
        list.position(|superspace| superspace.name == chosen)
    }

    /// The name of the superspace at `place`, or `all`.
    pub(super) fn name(&self, place: Option<usize>) -> &str {
        place.map_or(ALL_SUPERSPACE, |place| &self.list[place].name)
    }

    /// The host name for the superspace made for this machine: every other machine
    /// has a name of its own (fork issue 696).
    fn host_of(&self, place: Option<usize>) -> Option<&str> {
        let line = &self.list[place?];
        let made = line.origin == Origin::Machine && line.name == LOCAL_LABEL;
        self.host.as_deref().filter(|_| made)
    }

    /// The name as the person reads it, among others.
    pub(super) fn title(&self, place: Option<usize>) -> std::borrow::Cow<'_, str> {
        match self.host_of(place) {
            Some(host) => local_title(host).into(),
            None => self.name(place).into(),
        }
    }

    /// The same where it stands alone and room is short.
    fn short_title(&self, place: Option<usize>) -> &str {
        self.host_of(place).unwrap_or(self.name(place))
    }
}

impl Superspace {
    fn from_config(
        config: &SuperspaceConfig,
        origin: Origin,
        machines: &[&str],
        host: Option<&str>,
    ) -> Self {
        let rules = Rules::from_config(&config.rules, machines, host);
        let known = machines.iter().any(|label| rules.name(label));
        Self {
            name: config.name.clone(),
            origin,
            no_such_machine: rules.folders.is_empty() && !known,
            rules,
            not: Rules::from_config(&config.not, machines, host),
            look: config.look.clone(),
            hide_machine: config.hide_machine,
        }
    }

    fn of_machine(label: &str) -> Self {
        Self {
            name: label.to_owned(),
            origin: Origin::Machine,
            no_such_machine: false,
            rules: Rules {
                machines: vec![label.to_owned()],
                folders: Vec::new(),
            },
            not: Rules::default(),
            look: SpaceAppearance::default(),
            hide_machine: false,
        }
    }

    fn holds(&self, place: &Place<'_>) -> bool {
        self.rules.take(place) && !self.not.take(place)
    }

    /// Whether it is a table that a person wrote for one machine.
    fn is_the_line_of(&self, label: &str) -> bool {
        let one = self.rules.folders.is_empty() && self.rules.machines.len() == 1;
        self.origin == Origin::Table && one && self.rules.name(label)
    }

    /// Whether it holds a machine as a whole.
    fn holds_machine(&self, label: &str) -> bool {
        self.rules.name(label) && !self.not.name(label)
    }
}

/// What a superspace takes. The parts add up.
#[derive(Clone, Debug, Default)]
struct Rules {
    machines: Vec<String>,
    folders: Vec<Folder>,
}

impl Rules {
    fn from_config(rules: &SuperspaceRules, machines: &[&str], host: Option<&str>) -> Self {
        let named = rules.machine.iter();
        let named = named.map(|name| label_of(name, machines, host).to_owned());
        let home = crate::config::home_env().and_then(|home| home.into_string().ok());
        let own = rules.folder.iter().filter_map(|text| {
            // The home folder of this user can be anywhere.
            Some(Folder::new(&format!(
                "{}{}",
                home.as_deref()?,
                text.strip_prefix('~')?
            )))
        });
        let anywhere = rules.folder.iter().map(|text| Folder::new(text));
        Self {
            machines: named.collect(),
            folders: anywhere.chain(own).collect(),
        }
    }

    fn name(&self, label: &str) -> bool {
        let mut machines = self.machines.iter();
        machines.any(|machine| machine.eq_ignore_ascii_case(label))
    }

    fn take(&self, place: &Place<'_>) -> bool {
        let mut paths = place.folder.iter().chain(&place.repositories);
        self.name(place.machine)
            || paths.any(|path| self.folders.iter().any(|folder| folder.holds(path)))
    }
}

/// The label of the machine that a person calls `name`. This computer also goes by its
/// host name, as its line shows it, unless another machine has that label.
fn label_of<'a>(name: &'a str, machines: &[&str], host: Option<&str>) -> &'a str {
    let mut machines = machines.iter();
    let known = machines.any(|label| label.eq_ignore_ascii_case(name));
    let own = host.is_some_and(|host| {
        name.eq_ignore_ascii_case(host) || name.eq_ignore_ascii_case(&local_title(host))
    });
    if own && !known {
        LOCAL_LABEL
    } else {
        name
    }
}

/// This computer among other machines.
fn local_title(host: &str) -> String {
    format!("{host} (local)")
}

/// Where an agent works.
struct Place<'a> {
    machine: &'a str,
    folder: Option<Path<'a>>,
    /// The repository its space is a checkout of, and the one its folder is a worktree
    /// of. All worktrees share it.
    repositories: Vec<Path<'a>>,
}

impl<'a> Place<'a> {
    fn new(
        machine: &'a str,
        folder: Option<&'a str>,
        space: Option<&'a ClientShellWorkspace>,
        repository: Option<&'a str>,
    ) -> Self {
        let worktree = space.and_then(|space| space.worktree.as_ref());
        Self {
            machine,
            folder: folder.map(Path::new),
            repositories: {
                let of_space = worktree.map(|worktree| worktree.key.as_str());
                let known = of_space.into_iter().chain(repository);
                known.map(Path::new).collect()
            },
        }
    }
}

/// A folder of a rule. Under `~` it is in the home folder of any user on any
/// machine.
#[derive(Clone, Debug)]
struct Folder {
    home: bool,
    parts: Vec<String>,
}

impl Folder {
    fn new(text: &str) -> Self {
        let rest = text.strip_prefix('~');
        Self {
            home: rest.is_some(),
            parts: parts(rest.unwrap_or(text)).map(str::to_owned).collect(),
        }
    }

    /// Whether `path` is this folder or in it.
    fn holds(&self, path: &Path<'_>) -> bool {
        let inside = |path: &[&str]| {
            path.len() >= self.parts.len()
                && self.parts.iter().zip(path).all(|(own, part)| own == part)
        };
        if self.home {
            path.in_home().is_some_and(inside)
        } else {
            inside(&path.parts)
        }
    }
}

/// A folder as a machine sent it.
struct Path<'a> {
    parts: Vec<&'a str>,
}

impl<'a> Path<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            parts: parts(text).collect(),
        }
    }

    /// The part below the home folder. No machine says where that is, so it goes by
    /// where systems put them.
    fn in_home(&self) -> Option<&[&'a str]> {
        let (["root", rest @ ..]
        | ["home" | "Users", _, rest @ ..]
        | ["var", "home", _, rest @ ..]
        | [_, "Users", _, rest @ ..]) = self.parts.as_slice()
        else {
            return None;
        };
        Some(rest)
    }
}

fn parts(path: &str) -> impl Iterator<Item = &str> {
    let parts = path.split(['/', '\\']);
    parts.filter(|part| !part.is_empty() && *part != ".")
}

/// Each agent of a machine, and where it works.
fn agent_places<'a>(
    machine: &'a str,
    snapshot: &'a ClientShellSnapshot,
) -> impl Iterator<Item = (&'a crate::protocol::ClientShellAgent, Place<'a>)> {
    let spaces = snapshot.workspaces.iter();
    let spaces = spaces
        .map(|space| (space.workspace_id.as_str(), space))
        .collect::<HashMap<_, _>>();
    let panes = snapshot.panes.iter();
    let folders = panes
        .filter_map(|pane| Some((pane.pane_id.as_str(), pane.cwd.as_deref()?)))
        .collect::<HashMap<_, _>>();
    snapshot.agents.iter().map(move |agent| {
        let folder = folders.get(agent.pane_id.as_str()).copied();
        let space = spaces.get(agent.workspace_id.as_str()).copied();
        let repository = folder.and_then(|folder| snapshot.agent_repositories.get(folder));
        let repository = repository.map(String::as_str);
        (agent, Place::new(machine, folder, space, repository))
    })
}

/// The places of superspaces in [`Superspaces::list`].
type Places = Vec<usize>;

fn add(places: &mut Places, more: &Places) {
    places.extend(more);
    places.sort_unstable();
    places.dedup();
}

/// The superspaces that hold one machine, its spaces and its agents.
#[derive(Clone, Debug, Default)]
pub(super) struct Members {
    machine: Places,
    spaces: HashMap<String, Places>,
    agents: HashMap<String, Places>,
}

impl Members {
    /// A space is held when one of its agents is, or without any agent when its
    /// machine is held as a whole.
    pub(super) fn of(
        superspaces: &Superspaces,
        machine: &str,
        snapshot: Option<&ClientShellSnapshot>,
    ) -> Self {
        let all = superspaces.list();
        if all.is_empty() {
            return Self::default();
        }
        #[cfg(test)]
        tests::MADE.set(tests::MADE.get() + 1);
        let that = |held: &dyn Fn(&Superspace) -> bool| -> Places {
            let places = all.iter().enumerate();
            let places = places.filter(|(_, superspace)| held(superspace));
            places.map(|(place, _)| place).collect()
        };
        let mut members = Self {
            machine: that(&|superspace| superspace.holds_machine(machine)),
            ..Self::default()
        };
        let Some(snapshot) = snapshot else {
            return members;
        };
        for (agent, place) in agent_places(machine, snapshot) {
            let held = that(&|superspace| superspace.holds(&place));
            let space = members.spaces.entry(agent.workspace_id.clone());
            add(space.or_default(), &held);
            members.agents.insert(agent.pane_id.clone(), held);
        }
        for space in &snapshot.workspaces {
            let id = &space.workspace_id;
            if !members.spaces.contains_key(id) {
                let place = Place::new(machine, Some(&space.new_workspace_cwd), Some(space), None);
                let held =
                    that(&|superspace| superspace.rules.name(machine) && superspace.holds(&place));
                members.spaces.insert(id.clone(), held);
            }
        }
        members
    }
}

/// What one superspace holds of one machine.
#[derive(Clone, Copy)]
pub(super) struct Held<'a> {
    /// The place of the superspace in the list.
    pub(super) superspace: usize,
    members: &'a Members,
}

impl<'a> Held<'a> {
    pub(super) fn new(superspace: usize, members: &'a Members) -> Self {
        Self {
            superspace,
            members,
        }
    }

    /// Whether the whole machine is held, or some space of it.
    pub(super) fn some(&self) -> bool {
        let mut spaces = self.members.spaces.values();
        self.has(&self.members.machine) || spaces.any(|places| self.has(places))
    }

    pub(super) fn space(&self, workspace_id: &str) -> bool {
        self.holds(&self.members.spaces, workspace_id)
    }

    pub(super) fn agent(&self, pane_id: &str) -> bool {
        self.holds(&self.members.agents, pane_id)
    }

    /// What is not known yet is held: a filter that is wrong shows too much.
    fn holds(&self, places: &HashMap<String, Places>, id: &str) -> bool {
        places.get(id).is_none_or(|places| self.has(places))
    }

    fn has(&self, places: &Places) -> bool {
        places.contains(&self.superspace)
    }
}

impl ClientShellEndpoint {
    /// The host name of this machine, once its server said it.
    pub(super) fn local_host(&self) -> Option<&str> {
        let facts = self.snapshot.as_ref()?.resource_facts.as_ref();
        facts?
            .host_label
            .as_deref()
            .filter(|_| self.endpoint_id.is_local())
    }

    /// What `superspace` holds of what this machine lists. `None` is everything.
    pub(super) fn held(&self, superspace: Option<usize>) -> Option<Held<'_>> {
        Some(Held::new(superspace?, &self.members))
    }

    /// The same for its agents that stopped.
    pub(super) fn held_stopped(&self, superspace: Option<usize>) -> Option<Held<'_>> {
        Some(Held::new(superspace?, &self.stopped_members))
    }

    /// After a change of what this machine sent, of what the window remembers of it,
    /// or of its agents that stopped.
    pub(super) fn refresh_members(&mut self, superspaces: &Superspaces) {
        let remembered = self.remembered.as_ref();
        let remembered = remembered.map(|remembered| &*remembered.snapshot);
        let snapshot = self.snapshot.as_deref().or(remembered);
        let mut members = Members::of(superspaces, &self.label, snapshot);
        let stopped = self.stopped_rows().map(|stopped| &*stopped.rows.snapshot);
        let stopped = Members::of(superspaces, &self.label, stopped);
        // An agent that stopped keeps its space, when that is still there.
        for (space, held) in &stopped.spaces {
            if let Some(places) = members.spaces.get_mut(space) {
                add(places, held);
            }
        }
        self.members = members;
        self.stopped_members = stopped;
    }
}

impl ClientShellState {
    /// After a change of the machines or of the configuration.
    pub(super) fn refresh_superspaces(&mut self) {
        let machines = self.endpoints.iter();
        let machines = machines.filter(|machine| machine.status != ClientEndpointStatus::Disabled);
        let labels = machines.map(|machine| machine.label.as_str());
        self.config.superspaces.settle(labels);
        for endpoint in &mut self.endpoints {
            endpoint.refresh_members(&self.config.superspaces);
        }
    }

    /// Lists only what the superspace at `place` holds, or with `None` everything.
    /// It changes nothing but the lists. A person who chooses one also goes there:
    /// [`go_to_superspace`](Self::go_to_superspace).
    pub(super) fn choose_superspace(
        &mut self,
        place: Option<usize>,
        outcome: &mut ClientShellInput,
    ) {
        let choice = self.config.superspaces.choice_at(place);
        self.leave_superspace(&choice);
        self.config.superspaces.chosen = choice;
        // These are other rows, so there is nothing to move from where it was.
        self.config.sort_motion.restart();
        self.config.follow_workspace = true;
        self.config.follow_agent = true;
        self.reveal_focused_workspace = true;
        self.workspace_scroll = 0;
        self.agent_scroll = 0;
        self.navigate_workspace_id = None;
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }

    /// Whether the click was on the header.
    pub(super) fn click_superspaces(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let last_click = self.config.superspaces.last_click.take();
        let hits = &self.hits.superspaces;
        let line = hits.lines.iter().find(|(rect, _)| contains(*rect, point));
        let more = hits.more.filter(|(rect, _)| contains(*rect, point));
        if let Some((_, place)) = line.copied() {
            let now = std::time::Instant::now();
            // The first click of the two went there (fork issue 693).
            if last_click.is_some_and(|(last, at)| {
                last == place && now.duration_since(at) <= super::zero_peek::DOUBLE_CLICK
            }) {
                self.toggle_superspaces(outcome);
            } else {
                self.go_to_superspace(place, outcome);
                self.config.superspaces.last_click = Some((place, now));
            }
        } else if let Some((_, page)) = more {
            self.config.superspaces.page = Some(page);
            outcome.repaint = true;
        } else if contains(hits.add, point) {
            self.open_add_machine(outcome);
        } else if contains(hits.add_group, point) {
            self.open_new_group("", outcome);
        } else if contains(hits.add_menu, point) {
            self.open_add_menu(point, outcome);
        } else if contains(hits.fold, point) {
            self.toggle_superspaces(outcome);
        } else {
            return contains(hits.area, point);
        }
        true
    }

    pub(super) fn toggle_superspaces(&mut self, outcome: &mut ClientShellInput) {
        self.config.superspaces.folded = !self.config.superspaces.folded;
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::background_order::machine;
    use super::*;
    use crate::api::schema::AgentStatus;
    use crate::protocol::ClientShellWorktree;

    thread_local! {
        /// How often the members of a machine were worked out.
        pub(in crate::client::shell) static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A machine with one space per agent, each in its folder.
    fn sent(agents: &[(&str, &str)]) -> ClientShellSnapshot {
        let rows = agents.iter().map(|(name, _)| (*name, AgentStatus::Idle, 1));
        let mut snapshot = machine("boot", &rows.collect::<Vec<_>>(), "");
        let pane = snapshot.panes[0].clone();
        snapshot.panes = agents
            .iter()
            .map(|(name, folder)| {
                let mut pane = pane.clone();
                pane.pane_id = (*name).into();
                pane.cwd = Some((*folder).into());
                pane
            })
            .collect();
        snapshot
    }

    /// Without the lines of the machines next to a table.
    fn superspaces(text: &str) -> Superspaces {
        let mut config = toml::from_str::<Config>(text).expect("config");
        config.ui.superspace_machines = config.superspaces.is_empty();
        let mut superspaces = Superspaces::from_config(&config);
        superspaces.settle(["Local", "Laptop", "Studio"].into_iter());
        superspaces
    }

    fn written(tables: &str) -> Superspaces {
        superspaces(&format!("ui.superspaces = true\n{tables}"))
    }

    fn names(superspaces: &Superspaces) -> Vec<&str> {
        let list = superspaces.list().iter();
        list.map(|superspace| superspace.name.as_str()).collect()
    }

    /// The agents and the spaces of `snapshot` in the superspace at `place`.
    fn held(
        superspaces: &Superspaces,
        place: usize,
        label: &str,
        snapshot: &ClientShellSnapshot,
    ) -> (Vec<String>, Vec<String>) {
        let members = Members::of(superspaces, label, Some(snapshot));
        let held = Held::new(place, &members);
        let agents = snapshot.agents.iter().map(|agent| &agent.pane_id);
        let agents = agents.filter(|id| held.agent(id)).cloned().collect();
        let spaces = snapshot.workspaces.iter();
        let spaces = spaces.filter(|space| held.space(&space.workspace_id));
        let spaces = spaces.map(|space| space.label.clone()).collect();
        (agents, spaces)
    }

    fn agents(
        superspaces: &Superspaces,
        label: &str,
        snapshot: &ClientShellSnapshot,
    ) -> Vec<String> {
        held(superspaces, 0, label, snapshot).0
    }

    #[test]
    fn there_are_none_while_the_setting_is_off() {
        let off = superspaces("[[superspaces]]\nname = \"laptop\"\nmachine = \"laptop\"");
        assert!(off.list().is_empty());
    }

    #[test]
    fn without_a_table_each_machine_has_one() {
        let mut superspaces = written("");
        assert_eq!(names(&superspaces), ["Local", "Laptop", "Studio"]);
        let snapshot = sent(&[("writer", "/tmp")]);
        assert!(agents(&superspaces, "Laptop", &snapshot).is_empty());
        assert_eq!(held(&superspaces, 1, "Laptop", &snapshot).0, ["writer"]);

        superspaces.settle(["Local", "Lab", "Lab", "All"].into_iter());
        assert_eq!(names(&superspaces), ["Local", "Lab"]);
        superspaces.settle(["Local"].into_iter());
        assert!(superspaces.list().is_empty(), "nothing to choose");
        let written = written("[[superspaces]]\nname = \"site\"\nfolder = \"/srv\"");
        assert_eq!(
            names(&written),
            ["site"],
            "without the lines of the machines"
        );
    }

    /// `tables`, and the lines of the machines `labels` of a computer called `desk`.
    fn next_to_machines(tables: &str, labels: &[&str]) -> Superspaces {
        let config = toml::from_str::<Config>(&format!("ui.superspaces = true\n{tables}"));
        let mut superspaces = Superspaces::from_config(&config.expect("config"));
        superspaces.learn_host("desk");
        superspaces.settle(labels.iter().copied());
        superspaces
    }

    #[test]
    fn the_machines_keep_their_lines_below_the_tables() {
        const SITE: &str = "[[superspaces]]\nname = \"site\"\nfolder = \"/srv\"\n";
        let machines = ["Local", "Laptop", "Studio"];
        let superspaces = next_to_machines(SITE, &machines);
        assert_eq!(names(&superspaces), ["site", "Local", "Laptop", "Studio"]);
        assert_eq!(superspaces.title(Some(1)), "desk (local)");
        // With one machine its line would be `all` again.
        assert_eq!(names(&next_to_machines(SITE, &machines[..1])), ["site"]);
        // A table of one machine is its line, under the name that the person gave it.
        for (rules, lines) in [
            ("machine = \"laptop\"", &["mine", "Local", "Studio"][..]),
            ("machine = \"desk\"", &["mine", "Laptop", "Studio"]),
            (
                "machine = \"laptop\"\nfolder = \"/srv\"",
                &["mine", "Local", "Laptop", "Studio"],
            ),
            (
                "machine = [\"laptop\", \"studio\"]",
                &["mine", "Local", "Laptop", "Studio"],
            ),
        ] {
            let table = format!("[[superspaces]]\nname = \"mine\"\n{rules}");
            assert_eq!(names(&next_to_machines(&table, &machines)), lines);
        }
    }

    #[test]
    fn this_computer_goes_by_its_host_name_too() {
        let snapshot = sent(&[("writer", "/tmp")]);
        let holds = |name: &str, labels: &[&str]| {
            let table = format!("[[superspaces]]\nname = \"mine\"\nmachine = \"{name}\"");
            let superspaces = next_to_machines(&table, labels);
            let holding = labels.iter().copied();
            let holding = holding.filter(|label| {
                let members = Members::of(&superspaces, label, Some(&snapshot));
                Held::new(0, &members).agent("writer")
            });
            let holding = holding.map(str::to_owned).collect::<Vec<_>>();
            (holding, superspaces.no_such_machine(Some(0)))
        };
        for name in ["Local", "desk", "DESK", "desk (local)"] {
            assert_eq!(
                holds(name, &["Local", "Studio"]),
                (vec!["Local".into()], false),
                "{name}"
            );
        }
        // Another machine that has this name goes first.
        assert_eq!(holds("desk", &["Local", "Desk"]).0, ["Desk"]);
        assert_eq!(holds("dsek", &["Local", "Studio"]), (Vec::new(), true));
    }

    #[test]
    fn a_table_that_cannot_be_read_gives_no_superspace() {
        let superspaces = written("[[superspaces]]\nname = \"site\"\nfolder = \"srv\"");
        assert!(superspaces.list().is_empty());
    }

    #[test]
    fn a_folder_holds_agents_on_every_machine() {
        let superspaces =
            written("[[superspaces]]\nname = \"site\"\nfolder = [\"~/dev/site\", \"/srv/site/\"]");
        let snapshot = sent(&[
            ("mac", "/Users/dev/dev/site"),
            ("linux", "/home/dev/dev/site/pages"),
            ("root", "/root/dev/site"),
            ("windows", "C:\\Users\\dev\\dev\\site\\pages"),
            ("server", "/srv/site"),
            ("api", "/Users/dev/dev/site-api"),
            ("above", "/Users/dev/dev"),
            ("other", "/opt/dev/site"),
        ]);
        let (agents, spaces) = held(&superspaces, 0, "Laptop", &snapshot);
        assert_eq!(agents, ["mac", "linux", "root", "windows", "server"]);
        assert_eq!(spaces, agents, "a space goes with its agent");
        assert_eq!(held(&superspaces, 0, "Studio", &snapshot).0, agents);
        let members = Members::of(&superspaces, "Studio", Some(&sent(&[("above", "/srv")])));
        assert!(!Held::new(0, &members).some());
    }

    #[test]
    fn the_home_folder_of_this_user_can_be_anywhere() {
        let superspaces = written("[[superspaces]]\nname = \"site\"\nfolder = \"~/site\"");
        let home = crate::config::home_env().expect("home");
        let folder = std::path::Path::new(&home).join("site").join("pages");
        let snapshot = sent(&[("writer", &folder.display().to_string())]);
        assert_eq!(agents(&superspaces, "Local", &snapshot), ["writer"]);
    }

    #[test]
    fn a_folder_holds_the_worktrees_of_its_repository() {
        let superspaces = written("[[superspaces]]\nname = \"site\"\nfolder = \"~/dev/site\"");
        let mut snapshot = sent(&[
            ("main", "/Users/dev/dev/site"),
            ("linked", "/Users/dev/worktrees/site/fix"),
            ("other", "/Users/dev/worktrees/api/fix"),
        ]);
        for (space, repository, linked) in
            [(0, "site", false), (1, "site", true), (2, "site-api", true)]
        {
            snapshot.workspaces[space].worktree = Some(ClientShellWorktree {
                key: format!("/Users/dev/dev/{repository}/.git"),
                label: repository.into(),
                is_linked_worktree: linked,
            });
        }
        assert_eq!(
            agents(&superspaces, "Laptop", &snapshot),
            ["main", "linked"]
        );
    }

    #[test]
    fn a_folder_holds_an_agent_in_a_worktree_that_herdr_did_not_open() {
        let superspaces = written("[[superspaces]]\nname = \"site\"\nfolder = \"~/dev/site\"");
        let folders = [
            ("linked", "/Users/dev/trees/fix"),
            ("other", "/Users/dev/trees/api"),
            ("unknown", "/Users/dev/trees/old"),
        ];
        let mut snapshot = sent(&folders);
        for (at, repository) in ["site", "site-api"].into_iter().enumerate() {
            let key = format!("/Users/dev/dev/{repository}/.git");
            let folder = folders[at].1.to_owned();
            snapshot.agent_repositories.insert(folder, key);
        }
        let both = held(&superspaces, 0, "Laptop", &snapshot);
        assert_eq!(both, (vec!["linked".into()], vec!["linked".into()]));
        // Its space can be a checkout of another repository. Both count.
        snapshot.workspaces[1].worktree = Some(ClientShellWorktree {
            key: "/Users/dev/dev/site/.git".into(),
            label: "site".into(),
            is_linked_worktree: false,
        });
        assert_eq!(
            agents(&superspaces, "Laptop", &snapshot),
            ["linked", "other"]
        );
    }

    #[test]
    fn the_rules_add_up_and_not_takes_away() {
        let superspaces = written(
            r#"
[[superspaces]]
name = "mix"
machine = "LAPTOP"
folder = "~/dev/site"
not = { folder = "~/dev/site/old", machine = ["studio"] }
"#,
        );
        let snapshot = sent(&[
            ("site", "/home/dev/dev/site"),
            ("old", "/home/dev/dev/site/old"),
            ("notes", "/home/dev/notes"),
        ]);
        assert_eq!(agents(&superspaces, "Laptop", &snapshot), ["site", "notes"]);
        assert_eq!(agents(&superspaces, "Local", &snapshot), ["site"]);
        assert!(agents(&superspaces, "Studio", &snapshot).is_empty());
    }

    #[test]
    fn a_space_without_agents_is_held_with_its_whole_machine_only() {
        let superspaces = written(
            r#"
[[superspaces]]
name = "laptop"
machine = "laptop"
not = { folder = "/srv/old" }

[[superspaces]]
name = "site"
folder = "/srv"
"#,
        );
        let mut snapshot = sent(&[("new", ""), ("old", "")]);
        snapshot.agents.clear();
        snapshot.workspaces[0].new_workspace_cwd = "/srv/new".into();
        snapshot.workspaces[1].new_workspace_cwd = "/srv/old".into();
        assert_eq!(held(&superspaces, 0, "Laptop", &snapshot).1, ["new"]);
        assert!(held(&superspaces, 1, "Laptop", &snapshot).1.is_empty());
        // A machine that has sent nothing is held all the same.
        let members = Members::of(&superspaces, "Laptop", None);
        assert!(Held::new(0, &members).some());
        assert!(!Held::new(1, &members).some());
    }

    #[test]
    fn an_agent_can_be_in_several_and_a_space_holds_what_its_agents_do() {
        let superspaces = written(
            r#"
[[superspaces]]
name = "site"
folder = "/srv/site"

[[superspaces]]
name = "api"
folder = "/srv/api"

[[superspaces]]
name = "servers"
folder = "/srv"
"#,
        );
        let mut snapshot = sent(&[("site", "/srv/site"), ("api", "/srv/api")]);
        snapshot.agents[1].workspace_id = snapshot.workspaces[0].workspace_id.clone();
        let of = |place| held(&superspaces, place, "Laptop", &snapshot);
        assert_eq!(of(0), (vec!["site".into()], vec!["site".into()]));
        assert_eq!(of(1), (vec!["api".into()], vec!["site".into()]));
        assert_eq!(of(2).0, ["site", "api"]);
    }

    #[test]
    fn what_is_not_known_yet_is_not_hidden() {
        let superspaces = written("[[superspaces]]\nname = \"site\"\nfolder = \"/srv\"");
        let members = Members::of(&superspaces, "Laptop", Some(&sent(&[("away", "/opt")])));
        let held = Held::new(0, &members);
        assert!(!held.agent("away"));
        assert!(held.agent("new"));
        assert!(held.space("new"));
    }
}
