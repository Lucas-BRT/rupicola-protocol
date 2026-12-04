use iced::border::Radius;
use iced::widget::{
    button, checkbox, column, container, pick_list, progress_bar, row, scrollable, slider, text,
    text_input,
};
use iced::{Border, Color, Element, Font, Length, Theme};
use serde::{Deserialize, Serialize};

const PAPER: Color = Color::from_rgb(0.965, 0.957, 0.941); // #f6f4f0
const SHEET: Color = Color::from_rgb(0.984, 0.980, 0.969); // #fbfaf7
const BORDER_LIGHT: Color = Color::from_rgb(0.871, 0.855, 0.824); // #dedad2
const INK: Color = Color::from_rgb(0.114, 0.106, 0.094); // #1d1b18
const INK_MUTED: Color = Color::from_rgb(0.420, 0.396, 0.361); // #6b655c
const TERRACOTTA: Color = Color::from_rgb(0.761, 0.271, 0.094); // #c24518

const DARK_BG: Color = Color::from_rgb(0.098, 0.090, 0.082); // #191715
const DARK_SHEET: Color = Color::from_rgb(0.133, 0.122, 0.110); // #221f1c
const DARK_BORDER: Color = Color::from_rgb(0.220, 0.200, 0.184); // #38332f
const DARK_INK: Color = Color::from_rgb(0.910, 0.890, 0.855); // #e8e3da
const DARK_MUTED: Color = Color::from_rgb(0.620, 0.588, 0.545); // #9e968b
const DARK_TERRACOTTA: Color = Color::from_rgb(0.851, 0.357, 0.169); // #d95b2b

fn sheet_style(dark: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(if dark { DARK_SHEET } else { SHEET }.into()),
        border: Border {
            color: if dark { DARK_BORDER } else { BORDER_LIGHT },
            width: 1.0,
            radius: Radius::from(6.0),
        },
        ..container::Style::default()
    }
}

#[derive(Debug, Clone)]
enum Message {
    Page(Page),
    Name(String),
    Remove(usize),
    CycleStatus(usize),
    Search(String),
    Progress(usize, u8),
    Compact(bool),
    Filter(String),
    Edit(Option<usize>),
    DraftStatus(String),
    DraftProgress(u8),
    Save,
    Cancel,
    Theme,
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Projects,
    Settings,
}
#[derive(Clone, Serialize, Deserialize)]
struct Project {
    name: String,
    progress: u8,
    status: String,
}
struct Workspace {
    page: Page,
    projects: Vec<Project>,
    input: String,
    search: String,
    compact: bool,
    dark: bool,
    blocked: bool,
    filter: String,
    editing: Option<Option<usize>>,
    draft_status: String,
    draft_progress: u8,
    error: Option<String>,
}
impl Default for Workspace {
    fn default() -> Self {
        Self {
            page: Page::Overview,
            projects: vec![
                Project {
                    name: "Website refresh".into(),
                    progress: 65,
                    status: "In progress".into(),
                },
                Project {
                    name: "Customer interviews".into(),
                    progress: 10,
                    status: "Planned".into(),
                },
                Project {
                    name: "Release checklist".into(),
                    progress: 100,
                    status: "Completed".into(),
                },
            ],
            input: String::new(),
            search: String::new(),
            compact: false,
            dark: false,
            blocked: false,
            filter: "All statuses".into(),
            editing: None,
            draft_status: "Planned".into(),
            draft_progress: 0,
            error: None,
        }
    }
}
fn update(state: &mut Workspace, msg: Message) {
    match msg {
        Message::Page(p) => state.page = p,
        Message::Name(v) => state.input = v,
        Message::Search(v) => state.search = v,
        Message::CycleStatus(i) => {
            if let Some(p) = state.projects.get_mut(i) {
                p.status = match p.status.as_str() {
                    "Planned" => "In progress",
                    "In progress" => "Completed",
                    _ => "Planned",
                }
                .into();
            }
        }
        Message::Remove(i) => {
            if i < state.projects.len() {
                state.projects.remove(i);
            }
        }
        Message::Progress(i, v) => {
            if let Some(p) = state.projects.get_mut(i) {
                p.progress = v;
            }
        }
        Message::Compact(v) => state.compact = v,
        Message::Filter(v) => state.filter = v,
        Message::Theme => state.dark = !state.dark,
        Message::DraftStatus(v) => state.draft_status = v,
        Message::DraftProgress(v) => state.draft_progress = v,
        Message::Edit(index) => {
            state.editing = Some(index);
            if let Some(p) = index.and_then(|i| state.projects.get(i)) {
                state.input = p.name.clone();
                state.draft_status = p.status.clone();
                state.draft_progress = p.progress;
            } else {
                state.input.clear();
                state.draft_status = "Planned".into();
                state.draft_progress = 0;
            }
        }
        Message::Cancel => state.editing = None,
        Message::Save => {
            let name = state.input.trim();
            if name.is_empty() {
                state.error = Some("Enter a project name.".into());
                return;
            }
            let p = Project {
                name: name.into(),
                status: state.draft_status.clone(),
                progress: state.draft_progress,
            };
            if let Some(Some(i)) = state.editing {
                if let Some(existing) = state.projects.get_mut(i) {
                    *existing = p;
                }
            } else {
                state.projects.push(p);
            }
            state.editing = None;
        }
    }
    if !state.blocked {
        state.error = persist(state).err();
    }
}
fn view(state: &Workspace) -> Element<'_, Message> {
    let dark = state.dark;
    let muted = if dark { DARK_MUTED } else { INK_MUTED };
    let tab = |label: &'static str, page: Page| {
        let btn = button(text(label))
            .padding([7, 14])
            .on_press(Message::Page(page));
        if state.page == page {
            btn.style(button::primary)
        } else {
            btn.style(button::secondary)
        }
    };
    let nav = row![
        tab("Overview", Page::Overview),
        tab("Projects", Page::Projects),
        tab("Settings", Page::Settings)
    ]
    .spacing(8);
    let content = match state.page {
        Page::Overview => {
            let metric = |label: &'static str, value: usize| {
                container(
                    column![
                        text(label).size(12).color(muted),
                        text(value).size(28).font(Font::MONOSPACE)
                    ]
                    .spacing(6),
                )
                .padding(18)
                .width(Length::Fill)
                .style(sheet_style(dark))
            };
            column![
                text("Overview").size(22),
                row![
                    metric("Projects", state.projects.len()),
                    metric(
                        "In progress",
                        state
                            .projects
                            .iter()
                            .filter(|p| p.status == "In progress")
                            .count()
                    ),
                    metric(
                        "Completed",
                        state
                            .projects
                            .iter()
                            .filter(|p| p.status == "Completed")
                            .count()
                    )
                ]
                .spacing(12),
                text("Recent projects").size(16),
                column(state.projects.iter().rev().take(5).map(|p| {
                    container(
                        row![
                            text(&p.name).size(14).width(Length::Fill),
                            text(&p.status).size(12).font(Font::MONOSPACE).color(muted)
                        ]
                        .spacing(12),
                    )
                    .padding([12, 16])
                    .width(Length::Fill)
                    .style(sheet_style(dark))
                    .into()
                }))
                .spacing(8)
            ]
            .spacing(16)
        }
        Page::Projects => {
            let mut list = column![
                row![
                    text("Projects").size(22).width(Length::Fill),
                    button("Add project")
                        .padding([8, 14])
                        .on_press(Message::Edit(None))
                ]
                .align_y(iced::Alignment::Center),
                row![
                    text_input("Search projects", &state.search)
                        .on_input(Message::Search)
                        .width(Length::Fill),
                    pick_list(
                        ["All statuses", "Planned", "In progress", "Completed"].map(str::to_string),
                        Some(state.filter.clone()),
                        Message::Filter
                    )
                ]
                .spacing(10)
            ]
            .spacing(12);
            for (i, p) in state.projects.iter().enumerate().filter(|(_, p)| {
                p.name.to_lowercase().contains(&state.search.to_lowercase())
                    && (state.filter == "All statuses" || p.status == state.filter)
            }) {
                list = list.push(
                    container(
                        column![
                            row![
                                text(&p.name).size(14).width(Length::Fill),
                                button(p.status.as_str())
                                    .style(button::secondary)
                                    .on_press(Message::CycleStatus(i)),
                                button("Edit")
                                    .style(button::secondary)
                                    .on_press(Message::Edit(Some(i))),
                                button("Delete")
                                    .style(button::danger)
                                    .on_press(Message::Remove(i))
                            ]
                            .spacing(8)
                            .align_y(iced::Alignment::Center),
                            row![
                                slider(0..=100, p.progress, move |v| Message::Progress(i, v)),
                                text(format!("{}%", p.progress))
                                    .size(12)
                                    .font(Font::MONOSPACE)
                                    .color(muted)
                            ]
                            .spacing(12)
                            .align_y(iced::Alignment::Center),
                            progress_bar(0.0..=100.0, f32::from(p.progress))
                        ]
                        .spacing(if state.compact { 6 } else { 10 }),
                    )
                    .padding(if state.compact { [10, 14] } else { [14, 16] })
                    .width(Length::Fill)
                    .style(sheet_style(dark)),
                );
            }
            list
        }
        Page::Settings => column![
            text("Settings").size(22),
            container(
                column![
                    checkbox(state.compact)
                        .label("Compact project list")
                        .on_toggle(Message::Compact),
                    text("Projects and settings are stored locally.")
                        .size(12)
                        .color(muted)
                ]
                .spacing(12)
            )
            .padding(18)
            .width(Length::Fill)
            .style(sheet_style(dark))
        ]
        .spacing(14),
    };
    let header = container(
        row![
            text("Project workspace").size(22).width(Length::Fill),
            button(if state.dark {
                "Light theme"
            } else {
                "Dark theme"
            })
            .style(button::secondary)
            .on_press(Message::Theme)
        ]
        .align_y(iced::Alignment::Center),
    )
    .padding([18, 28])
    .width(Length::Fill)
    .style(sheet_style(dark));
    let tabs = container(nav).padding([12, 28]).width(Length::Fill);
    let mut body_col = column![].spacing(12);
    if let Some(err) = &state.error {
        body_col = body_col.push(text(err).size(13));
    }
    body_col = body_col.push(content);
    let body = container(scrollable(body_col).height(Length::Fill))
        .padding([16, 28])
        .width(Length::Fill)
        .height(Length::Fill);
    let main = column![header, tabs, body]
        .width(Length::Fill)
        .height(Length::Fill);
    if state.editing.is_some() {
        let mut editor = column![
            text(if state.editing == Some(None) {
                "Add project"
            } else {
                "Edit project"
            })
            .size(20),
            text("Project name").size(12).color(muted),
            text_input("Project name", &state.input).on_input(Message::Name),
            text("Status").size(12).color(muted),
            pick_list(
                ["Planned", "In progress", "Completed"].map(str::to_string),
                Some(state.draft_status.clone()),
                Message::DraftStatus
            ),
            text("Progress").size(12).color(muted),
            row![
                slider(0..=100, state.draft_progress, Message::DraftProgress),
                text(format!("{}%", state.draft_progress))
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(muted)
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center),
        ]
        .spacing(10)
        .padding(24);
        if let Some(err) = &state.error {
            editor = editor.push(text(err).size(13));
        }
        editor = editor.push(
            row![
                button("Cancel")
                    .style(button::secondary)
                    .on_press(Message::Cancel),
                button("Save project").on_press(Message::Save)
            ]
            .spacing(10),
        );
        container(container(editor).width(480).style(sheet_style(dark)))
            .center(Length::Fill)
            .into()
    } else {
        main.into()
    }
}
fn main() -> iced::Result {
    iced::application(load, update, view)
        .title("Project workspace")
        .theme(|s: &Workspace| {
            if s.dark {
                Theme::custom(
                    "Workbench Dark",
                    iced::theme::Palette {
                        background: DARK_BG,
                        text: DARK_INK,
                        primary: DARK_TERRACOTTA,
                        success: Color::from_rgb(0.282, 0.569, 0.420),
                        warning: Color::from_rgb(0.831, 0.584, 0.145),
                        danger: Color::from_rgb(0.863, 0.255, 0.255),
                    },
                )
            } else {
                Theme::custom(
                    "Workbench",
                    iced::theme::Palette {
                        background: PAPER,
                        text: INK,
                        primary: TERRACOTTA,
                        success: Color::from_rgb(0.184, 0.435, 0.306),
                        warning: Color::from_rgb(0.631, 0.384, 0.027),
                        danger: Color::from_rgb(0.725, 0.110, 0.110),
                    },
                )
            }
        })
        .run()
}

#[derive(Serialize, Deserialize)]
struct Saved {
    projects: Vec<Project>,
    compact: bool,
    dark: bool,
}
fn path() -> Result<std::path::PathBuf, String> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        })
        .ok_or("No data directory")?;
    Ok(base.join("rupicola-examples/iced-workspace.json"))
}
fn persist(s: &Workspace) -> Result<(), String> {
    let path = path()?;
    let dir = path.parent().ok_or("No data directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let bytes = serde_json::to_vec(&Saved {
        projects: s.projects.clone(),
        compact: s.compact,
        dark: s.dark,
    })
    .map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("Could not save: {e}"))
}
fn load() -> Workspace {
    let mut state = Workspace::default();
    let result = path().and_then(|p| match std::fs::read(p) {
        Ok(bytes) => serde_json::from_slice::<Saved>(&bytes)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    });
    match result {
        Ok(Some(saved)) => {
            state.projects = saved.projects;
            state.compact = saved.compact;
            state.dark = saved.dark;
        }
        Ok(None) => {}
        Err(e) => {
            state.blocked = true;
            state.error = Some(format!("Could not load saved data; saving disabled: {e}"));
        }
    }
    state
}
