use std::collections::{HashMap, HashSet};

use iced::{
    Alignment::Center,
    Border, Color, ContentFit, Element, Font, Length, Size, Task, Theme,
    advanced::graphics::core::widget,
    alignment,
    font::Weight,
    widget::{
        Canvas, Column, Id, Image, Row, Space, button, column, container, operation, responsive,
        scrollable, stack, svg, text,
    },
};
use kira::sound::static_sound::StaticSoundData;
use log::{debug, warn};

use crate::{
    elements::{
        common::{self, CommonAssets, action_row, primary_button, secondary_button},
        icon_button::{IconButtonColors, IconButtonInteraction, IconButtonSize, icon_button},
        selectable::{
            SectionShape, SelectionDirection, SelectionGrid, SelectionPosition, is_focused_at,
        },
    },
    enums::{FormInfo, Gender, IOAction, PokemonEntry, PokemonInfo},
    screen::info::{
        arrow_layer::ARROW,
        info::{self, Info},
        relations::{LABEL_H, ROW_SPACING, SCROLL_ROW_FRACTION, capitalize},
    },
};

mod section {
    pub const TOP_BUTTONS: usize = 0;
    pub const FORMS: usize = 1;
    pub const BUTTONS: usize = 2;
}

fn escape(
    sections: &[SectionShape],
    section: usize,
    _row: usize,
    col: usize,
    direction: SelectionDirection,
) -> Option<SelectionPosition> {
    use SelectionDirection::*;

    let at = |section: usize, row: usize, col: usize| Some(SelectionPosition { section, row, col });

    // Column in `to` that sits under the current column's horizontal center.
    let map_col = |to: usize| {
        let from_cols = sections[section].cols as f32;
        let to_cols = sections[to].cols;
        let x = (col as f32 + 0.5) / from_cols;
        ((x * to_cols as f32) as usize).min(to_cols.saturating_sub(1))
    };

    match (section, direction) {
        (section::TOP_BUTTONS, Down) => {
            let c = map_col(section::FORMS).min(sections[section::FORMS].cols_in_row(0) - 1);
            at(section::FORMS, 0, c)
        }
        (section::FORMS, Up) => at(section::TOP_BUTTONS, 0, map_col(section::TOP_BUTTONS)),

        (section::FORMS, Down) => at(section::BUTTONS, 0, map_col(section::BUTTONS)),
        (section::BUTTONS, Up) => {
            let last = sections[section::FORMS].rows - 1;
            let c = map_col(section::FORMS).min(sections[section::FORMS].cols_in_row(last) - 1);
            at(section::FORMS, last, c)
        }

        _ => None,
    }
}

fn build_selection_grid(top_cols: usize, forms: SectionShape) -> SelectionGrid {
    SelectionGrid::new(
        vec![
            SectionShape::grid(1, top_cols),
            forms,
            SectionShape::grid(1, 7),
        ],
        section::FORMS,
        escape,
    )
}

struct Derived {
    entry: PokemonEntry,
    info: PokemonInfo,
    relations: Option<Vec<String>>,
    is_mega: bool,
    is_gmax: bool,
    selection: SelectionGrid,
    selected_gender: Gender,
    base_name: Option<String>,
}

fn derive(info_ptr: &Info) -> Derived {
    let current = info_ptr.get_current();
    let info = info_ptr.get_pokemon_info(Some(current.key.clone()));

    let parent_key = info
        .evolves_from
        .as_ref()
        .and_then(|from| from.first())
        .cloned();
    let parent = parent_key
        .as_ref()
        .map(|p| info_ptr.get_pokemon_info(Some(p.clone())));
    let is_mega = parent
        .as_ref()
        .and_then(|p| p.mega.as_ref())
        .is_some_and(|m| m.first() == Some(&current.key))
        || info.mega_type.is_some();
    let is_gmax = parent
        .as_ref()
        .and_then(|p| p.gmax.as_ref())
        .is_some_and(|g| g == &current.key);
    let base_name = if is_mega || is_gmax { parent_key } else { None };

    let top_cols: usize = if info.gender.single_icon() { 2 } else { 3 };
    // cells per row: 1 for Both/Genderless, 2 for dimorphic (matches form_rows)
    let widths: Vec<usize> = std::iter::once(info.gender)
        .chain(
            info.relations
                .iter()
                .flatten()
                .map(|r| info_ptr.get_pokemon_info(Some(r.clone())).gender),
        )
        .map(|g| if g.single_icon() { 1 } else { 2 })
        .collect();

    let selection = build_selection_grid(top_cols, SectionShape::ragged_rows(widths));
    let selected_gender = if info.gender.single_icon() {
        info.gender
    } else {
        Gender::Female
    };

    Derived {
        relations: info.relations.clone(),
        entry: current,
        info,
        is_mega,
        is_gmax,
        selection,
        selected_gender,
        base_name,
    }
}

type RenderKey = (String, FormInfo);

#[derive(Debug)]
pub struct Forms {
    pub return_to: Option<Box<Info>>,

    current_entry: PokemonEntry,
    current_info: PokemonInfo,
    base_name: Option<String>,

    relations: Option<Vec<String>>,

    form_location: String,
    renders: HashMap<RenderKey, iced::widget::image::Handle>,
    pending: HashSet<RenderKey>,

    selected_gender: Gender,
    shiny: bool,
    is_mega: bool,
    is_gmax: bool,

    arrow_icon: svg::Handle,
    close_icon: svg::Handle,
    missingno: iced::widget::image::Handle,
    outline_svg: svg::Handle,

    male_icon: svg::Handle,
    female_icon: svg::Handle,
    monomorphic_icon: svg::Handle,
    genderless_icon: svg::Handle,
    shiny_icon: svg::Handle,

    up_interaction: IconButtonInteraction,
    down_interaction: IconButtonInteraction,
    close_interaction: IconButtonInteraction,

    selection: SelectionGrid,

    scroll_id: widget::Id,
}

#[derive(Clone, Debug)]
pub enum Message {
    IOInput(IOAction),

    ToggleFemale,
    ToggleMale,
    ToggleShiny,
    Noop,

    JumpToPokemon(String),

    UpInteraction(IconButtonInteraction),
    DownInteraction(IconButtonInteraction),
    CloseInteraction(IconButtonInteraction),

    InfoBtn,
    RelationsBtn,
    FormBtn,
    CryBtn,

    RenderLoaded(RenderKey, Result<Vec<iced::widget::image::Handle>, String>),

    Info(info::Message),
}

pub enum Action {
    None,
    Run(Task<Message>),
    Return(Box<Info>, Task<crate::info::Message>),
    OpenRelations,
    PlayCry(StaticSoundData),
}

impl Forms {
    pub fn new(return_to: Box<Info>, form_location: String) -> (Self, Task<Message>) {
        let d = derive(&return_to);

        let mut this = Self {
            return_to: Some(return_to),
            current_entry: d.entry,
            current_info: d.info,
            base_name: d.base_name,
            relations: d.relations,
            selection: d.selection,
            selected_gender: d.selected_gender,

            form_location,
            renders: HashMap::new(),
            pending: HashSet::new(),

            shiny: false,
            is_mega: d.is_mega,
            is_gmax: d.is_gmax,

            arrow_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/info_screen/arrow.svg").as_slice(),
            ),
            close_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/x.svg").as_slice(),
            ),

            missingno: iced::widget::image::Handle::from_bytes(
                include_bytes!("../../../assets/missingno.png").as_slice(),
            ),
            outline_svg: svg::Handle::from_memory(
                include_bytes!("../../../assets/info_screen/sprite_outline.svg").as_slice(),
            ),

            shiny_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/forms_screen/shiny.svg").as_slice(),
            ),
            male_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/forms_screen/male.svg").as_slice(),
            ),
            female_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/forms_screen/female.svg").as_slice(),
            ),
            genderless_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/forms_screen/genderless.svg").as_slice(),
            ),
            monomorphic_icon: svg::Handle::from_memory(
                include_bytes!("../../../assets/forms_screen/monomorphic.svg").as_slice(),
            ),

            up_interaction: IconButtonInteraction::default(),
            down_interaction: IconButtonInteraction::default(),
            close_interaction: IconButtonInteraction::default(),

            scroll_id: Id::unique(),
        };
        let task = this.load_renders();
        (this, task)
    }

    fn refresh(&mut self) {
        let Some(ptr) = self.return_to.as_ref() else {
            return;
        };
        let d = derive(ptr);
        self.current_entry = d.entry;
        self.current_info = d.info;
        self.relations = d.relations;
        self.is_mega = d.is_mega;
        self.is_gmax = d.is_gmax;
        self.selection = d.selection;
        self.selected_gender = d.selected_gender;
        self.base_name = d.base_name;

        self.close_interaction = IconButtonInteraction::None;
        self.down_interaction = IconButtonInteraction::None;
        self.up_interaction = IconButtonInteraction::None;
    }

    fn scroll_to_row(&self, row: usize) -> Task<Message> {
        let n = self.form_rows().len();
        if n <= 1 {
            return Task::none();
        }
        operation::snap_to(
            self.scroll_id.clone(),
            scrollable::RelativeOffset {
                x: 0.0,
                y: row.min(n - 1) as f32 / (n - 1) as f32,
            },
        )
    }

    fn scroll_to_selection(&self) -> Task<Message> {
        match self.selection.position {
            Some(pos) if pos.section == section::FORMS => self.scroll_to_row(pos.row),
            Some(_) => Task::none(), // focus is on a button row, leave the scroll alone
            None => self.scroll_to_row(0), // current Pokémon is always row 0
        }
    }

    fn navigate(&mut self, dir: SelectionDirection) -> Action {
        self.selection.navigate(dir);
        Action::Run(self.scroll_to_selection())
    }

    fn step(&mut self, delta: isize) -> Action {
        let Some(info) = self.return_to.as_mut() else {
            warn!("No info to return to from step!");
            return Action::None;
        };
        let step_task = info.step(delta).map(Message::Info);
        self.refresh();
        let render_task = self.load_renders();
        Action::Run(Task::batch([
            step_task,
            render_task,
            self.scroll_to_selection(),
        ]))
    }

    fn load_renders(&mut self) -> Task<Message> {
        let missing: Vec<RenderKey> = self
            .form_rows()
            .into_iter()
            .flatten()
            .filter(|k| !self.renders.contains_key(k) && !self.pending.contains(k))
            .collect();
        let relations: Vec<String> = self
            .form_rows()
            .into_iter()
            .flatten()
            .map(|rk| rk.0)
            .collect();

        let mut tasks: Vec<_> = missing
            .into_iter()
            .map(|key| {
                self.pending.insert(key.clone());
                let dir = self.form_location.clone();
                let (name, form) = key.clone();
                // mega/gmax renders live under the base species' folder
                let folder_name = if form.mega || form.gmax {
                    self.base_name.clone().unwrap_or_else(|| name.clone())
                } else {
                    name.clone()
                };
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            crate::io::get_form_renders(dir, folder_name, form)
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r.map_err(|e| e.to_string()))
                    },
                    move |res| Message::RenderLoaded(key.clone(), res),
                )
            })
            .collect();

        let info = self.return_to.as_mut().unwrap();

        let load_task = info.load_sprites(&relations).map(Message::Info);
        tasks.push(load_task);

        Task::batch(tasks)
    }

    fn focused_message(&self) -> Option<Message> {
        let SelectionPosition { section, row, col } = self.selection.position?;

        match section {
            section::TOP_BUTTONS => {
                if self.current_info.gender.single_icon() {
                    if col == 1 {
                        Some(Message::ToggleShiny)
                    } else {
                        None
                    }
                } else {
                    match col {
                        0 => Some(Message::ToggleFemale),
                        1 => Some(Message::ToggleMale),
                        2 => Some(Message::ToggleShiny),
                        _ => None,
                    }
                }
            }
            section::FORMS => {
                let rows = self.form_rows();
                let (name, _form) = rows.get(row)?.get(col)?;

                Some(Message::JumpToPokemon(name.clone()))
            }
            section::BUTTONS => match col {
                0 => Some(Message::UpInteraction(IconButtonInteraction::Released)),
                1 => Some(Message::DownInteraction(IconButtonInteraction::Released)),
                2 => Some(Message::InfoBtn),
                3 => Some(Message::RelationsBtn),
                4 => Some(Message::FormBtn),
                5 => Some(Message::CryBtn),
                6 => Some(Message::CloseInteraction(IconButtonInteraction::Released)),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn update(&mut self, msg: Message) -> Action {
        match msg {
            Message::IOInput(input) => match input {
                IOAction::ScrollUp => {
                    if self.selection.position.is_none() {
                        Action::Run(Task::done(Message::UpInteraction(
                            IconButtonInteraction::Released,
                        )))
                    } else {
                        self.navigate(SelectionDirection::Up)
                    }
                }
                IOAction::ScrollDown => {
                    if self.selection.position.is_none() {
                        Action::Run(Task::done(Message::DownInteraction(
                            IconButtonInteraction::Released,
                        )))
                    } else {
                        self.navigate(SelectionDirection::Down)
                    }
                }
                IOAction::Left => self.navigate(SelectionDirection::Left),
                IOAction::Right => self.navigate(SelectionDirection::Right),
                IOAction::Select => match self.focused_message() {
                    Some(message) => self.update(message),
                    None => Action::None,
                },
            },
            Message::ToggleFemale => {
                if self.selected_gender == Gender::Male {
                    self.selected_gender = Gender::Female;
                }
                Action::None
            }
            Message::ToggleMale => {
                if self.selected_gender == Gender::Female {
                    self.selected_gender = Gender::Male;
                }
                Action::None
            }
            Message::ToggleShiny => {
                self.shiny = !self.shiny;
                Action::Run(self.load_renders())
            }
            Message::JumpToPokemon(key) => {
                let Some(info) = self.return_to.as_mut() else {
                    return Action::None;
                };
                if info.get_current().key.eq_ignore_ascii_case(&key) {
                    return Action::None; // already showing it
                }

                debug!("Jumping to {}", key);
                let jump = info.jump_to(&key);
                self.refresh();
                let renders = self.load_renders();
                Action::Run(Task::batch([
                    jump.map(Message::Info),
                    renders,
                    self.scroll_to_selection(),
                ]))
            }
            Message::UpInteraction(i) => {
                if i == IconButtonInteraction::Released {
                    self.up_interaction = IconButtonInteraction::Hovered;
                    return self.step(1);
                }
                self.up_interaction = i;
                Action::None
            }
            Message::DownInteraction(i) => {
                if i == IconButtonInteraction::Released {
                    self.down_interaction = IconButtonInteraction::Hovered;
                    return self.step(-1);
                }
                self.down_interaction = i;
                Action::None
            }
            Message::CloseInteraction(i) => {
                if i == IconButtonInteraction::Released {
                    self.close_interaction = IconButtonInteraction::Hovered;
                    match self.return_to.take() {
                        Some(info) => Action::Return(info, Task::none()),
                        None => Action::None,
                    }
                } else {
                    self.close_interaction = i;
                    Action::None
                }
            }
            Message::Info(msg) => match self.return_to.as_mut().unwrap().update(msg) {
                info::Action::Run(task) => Action::Run(task.map(Message::Info)),
                info::Action::PlayCry(sound) => Action::PlayCry(sound),
                _ => Action::None,
            },
            Message::InfoBtn => match self.return_to.take() {
                Some(info) => Action::Return(info, Task::none()),
                None => Action::None,
            },
            Message::RelationsBtn => Action::OpenRelations,
            Message::FormBtn => Action::None,
            Message::CryBtn => {
                let Some(info) = self.return_to.as_mut() else {
                    return Action::None;
                };
                Action::Run(info.play_cry().map(Message::Info))
            }
            Message::RenderLoaded(key, res) => {
                self.pending.remove(&key);
                match res.map(|h| h.into_iter().next()) {
                    Ok(Some(handle)) => {
                        self.renders.insert(key, handle);
                    }
                    Ok(None) => warn!("No render returned for {key:?}"),
                    Err(e) => warn!("Render load failed for {key:?}: {e}"),
                }
                Action::None
            }
            Message::Noop => Action::None,
        }
    }

    fn form_cell<'a>(
        &'a self,
        key: &RenderKey,
        w: f32,
        sprite_h: f32,
        selected: bool,
        focused: bool,
    ) -> Element<'a, Message> {
        let scale_factor = if selected { 1.0 } else { 0.9 };
        let buff_h = (sprite_h * scale_factor) * 0.10;
        let buff_w = w * scale_factor * 0.10;

        let unfocused = self.selection.position.is_none();
        let outline_color = if unfocused && selected {
            Color::from_rgb8(180, 180, 180)
        } else {
            common::colors::SECONDARY_FOCUS
        };

        let outline = svg(self.outline_svg.clone())
            .width(Length::Fixed((w * scale_factor) + buff_w))
            .height(Length::Fixed((sprite_h * scale_factor) + buff_h))
            .style(move |_, _| svg::Style {
                color: Some(outline_color),
            });

        let sprite: Element<_> = match self.renders.get(key) {
            Some(h) => Image::new(h.clone())
                .width(Length::Fill)
                .height(Length::Fixed(sprite_h * scale_factor))
                .content_fit(ContentFit::Contain)
                .into(),
            None => Space::new().height(sprite_h * scale_factor).into(),
        };

        let info = self.return_to.as_ref().unwrap();
        let current = info.get_current().key;
        let content: Element<_> =
            if (self.renders.get(key).is_some_and(|_| key.0 == current) && unfocused && selected)
                || focused
            {
                stack![sprite, outline].into()
            } else {
                sprite.into()
            };

        let (name, _form) = key;
        let label = self
            .return_to
            .as_ref()
            .unwrap()
            .get_pokemon_info(Some(name.clone()))
            .display_name
            .unwrap_or_else(|| capitalize(name));

        container(
            column![content, text(label).size(14).color(Color::WHITE)]
                .align_x(Center)
                .spacing(4),
        )
        .width(w * scale_factor)
        .height((sprite_h * scale_factor) + LABEL_H)
        .into()
    }

    fn form_row<'a>(
        &'a self,
        row_idx: usize,
        cells: &[RenderKey],
        width: f32,
        height: f32,
    ) -> Element<'a, Message> {
        let n = cells.len().max(1) as f32;
        let col_w = width / n;
        // same gutter rule as evo_fit, so sizes match the evolution screen
        let gutter = if n > 1.0 {
            (col_w * 0.30).max(ARROW + 16.0)
        } else {
            0.0
        };
        let node_w = col_w - gutter;
        let sprite_h = (height - LABEL_H - 8.0).max(40.0);
        let focus = self.selection.position;

        let r: Row<'_, Message> = Row::with_children(cells.iter().enumerate().map(|(col, k)| {
            let focused = is_focused_at(focus, section::FORMS, row_idx, col);
            let selected = k.1.gender == self.selected_gender;
            container(self.form_cell(k, node_w, sprite_h, selected, focused))
                .width(col_w)
                .center_x(col_w)
                .into()
        }));
        container(r)
            .width(Length::Fill)
            .height(height)
            .center_y(height)
            .center_x(Length::Fill)
            .into()
    }

    fn form_rows(&self) -> Vec<Vec<RenderKey>> {
        let Some(info) = self.return_to.as_ref() else {
            return vec![];
        };
        let current = &self.current_entry.key;

        std::iter::once(current.clone())
            // get all relations
            .chain(self.relations.iter().flatten().cloned())
            .map(|name| {
                let is_current = &name == current;
                let gender = if is_current {
                    self.current_info.gender.clone()
                } else {
                    info.get_pokemon_info(Some(name.clone())).gender
                };
                let genders = match gender {
                    Gender::Dimorphic => vec![Gender::Female, Gender::Male],
                    _ => vec![gender],
                };
                let mega_type = info.get_pokemon_info(Some(name.clone())).mega_type;
                genders
                    .into_iter()
                    .map(|gender| {
                        let form = FormInfo {
                            shiny: self.shiny,
                            // mega/gmax only apply to the current Pokémon
                            mega: is_current && self.is_mega,
                            gmax: is_current && self.is_gmax,
                            gender,
                            mega_type,
                        };
                        (name.clone(), form)
                    })
                    .collect()
            })
            .collect()
    }

    fn forms_view<'a>(&'a self, size: Size) -> Element<'a, Message> {
        let rows = self.form_rows();

        // no related forms: a single row that fills the area
        if rows.len() <= 1 {
            return match rows.first() {
                Some(cells) => self.form_row(0, cells, size.width, size.height),
                None => Space::new().into(),
            };
        }

        // related forms: scrollable rows, each slightly shorter than the viewport
        let row_h = size.height * SCROLL_ROW_FRACTION;
        let width = size.width - 12.0; // scrollbar
        scrollable(
            Column::with_children(
                rows.iter()
                    .enumerate()
                    .map(|(i, cells)| self.form_row(i, cells, width, row_h)),
            )
            .spacing(ROW_SPACING)
            .width(Length::Fill),
        )
        .id(self.scroll_id.clone())
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    pub fn top_view<'a>(&'a self, common: &'a CommonAssets) -> Element<'a, Message> {
        let background = container(
            Canvas::new(&common.scanlines)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_| iced::widget::container::Style {
            background: Some(iced::Background::Color(common::colors::BACKGROUND)),
            ..Default::default()
        });

        let mut font = Font::with_name("Open Sans SemiBold");
        font.weight = Weight::Semibold;

        let header = container(
            column![
                text!("Pokémon Info")
                    .size(24.0)
                    .color(common::colors::TEXT_DARK)
                    .font(font),
                text!("Forms view")
                    .size(16.0)
                    .font(common::CONDENSED)
                    .color(common::colors::TEXT_LIGHT)
            ]
            .spacing(5.0)
            .padding(10.0),
        )
        .width(Length::Fill)
        .height(Length::Fixed(80.0))
        .style(|_| iced::widget::container::Style {
            background: Some(iced::Background::Color(common::colors::CARD_BG)),
            border: Border {
                radius: 10.0.into(),
                width: 1.0,
                color: common::colors::TEXT_DARK,
            },
            shadow: common::default_shadow(),
            ..Default::default()
        });

        let info = self.return_to.as_ref().unwrap();
        let image = info.get_sprite(&self.current_entry.key);
        let handle = match image {
            Some(h) => h,
            None => self.missingno.clone(),
        };
        let sprite: Element<_> = container(Image::new(handle).width(Length::Fill))
            .width(Length::Fixed(320.0))
            .into();

        stack![
            background,
            column![container(header).padding(20.0)],
            container(sprite)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(alignment::Horizontal::Center)
                .align_y(alignment::Vertical::Bottom)
                .padding(8)
        ]
        .into()
    }

    pub fn bottom_view<'a>(&'a self, common: &'a CommonAssets) -> Element<'a, Message> {
        let focus: Option<SelectionPosition> = self.selection.position();

        const BASE_SIZE: f32 = 54.0;
        const SELECTED_SIZE: f32 = 64.0;

        let icon = |handle: &svg::Handle,
                    size: f32,
                    focused: bool,
                    on_press: Message|
         -> Element<'a, Message> {
            let border_color = if focused {
                common::colors::SECONDARY_FOCUS
            } else {
                Color::TRANSPARENT
            };
            button(svg(handle.clone()).width(Length::Fill).height(Length::Fill))
                .padding(BORDER_W)
                .width(size)
                .height(size)
                .on_press(on_press)
                .style(move |_, _| iced::widget::button::Style {
                    border: Border {
                        color: border_color,
                        width: BORDER_W,
                        radius: (size / 2.0).into(), // full circle at any size
                    },
                    ..Default::default()
                })
                .into()
        };

        let icon_size =
            |selected: bool| -> f32 { if selected { SELECTED_SIZE } else { BASE_SIZE } };

        // overlap but whatever
        let single_icon_focused = is_focused_at(focus, section::TOP_BUTTONS, 0, 0);

        let female_focused = is_focused_at(focus, section::TOP_BUTTONS, 0, 0);
        let male_focused = is_focused_at(focus, section::TOP_BUTTONS, 0, 1);
        let shiny_col = if self.current_info.gender.single_icon() {
            1
        } else {
            2
        };
        let shiny_focused = is_focused_at(focus, section::TOP_BUTTONS, 0, shiny_col);

        const SLOT: f32 = SELECTED_SIZE; // largest the shiny button ever gets
        const BORDER_W: f32 = 4.0;

        let female_size = icon_size(self.selected_gender == Gender::Female);
        let male_size = icon_size(self.selected_gender == Gender::Male);
        let shiny_size = icon_size(self.shiny);

        let female_button = icon(
            &self.female_icon,
            female_size,
            female_focused,
            Message::ToggleFemale,
        );
        let male_button = icon(
            &self.male_icon,
            male_size,
            male_focused,
            Message::ToggleMale,
        );
        let shiny_button = icon(
            &self.shiny_icon,
            shiny_size,
            shiny_focused,
            Message::ToggleShiny,
        );

        let female_slot = container(female_button).center(SLOT);
        let male_slot = container(male_button).center(SLOT);
        let shiny_slot = container(shiny_button).center(SLOT);

        let gender_icons: Vec<Element<'a, Message>> = match self.current_info.gender {
            Gender::Both => vec![
                container(icon(
                    &self.monomorphic_icon,
                    BASE_SIZE,
                    single_icon_focused,
                    Message::Noop,
                ))
                .center(SLOT)
                .into(),
            ],
            Gender::Genderless => vec![
                container(icon(
                    &self.genderless_icon,
                    BASE_SIZE,
                    single_icon_focused,
                    Message::Noop,
                ))
                .center(SLOT)
                .into(),
            ],
            _ => vec![female_slot.into(), male_slot.into()],
        };

        let icon_row = Row::with_children(gender_icons)
            .push(shiny_slot)
            .spacing(4)
            .padding(20.0);

        let chain_background = container(responsive(move |size| self.forms_view(size)))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(20)
            .style(|_: &Theme| container::Style {
                border: iced::Border {
                    color: Color::WHITE,
                    width: 2.0,
                    radius: 20.0.into(),
                },
                background: Some(iced::Background::Color(common::colors::CARD_BORDER)),
                ..Default::default()
            });

        let up_focused = is_focused_at(focus, section::BUTTONS, 0, 0);
        let down_focused = is_focused_at(focus, section::BUTTONS, 0, 1);
        let info_focused = is_focused_at(focus, section::BUTTONS, 0, 2);
        let relations_focused = is_focused_at(focus, section::BUTTONS, 0, 3);
        let forms_focused = is_focused_at(focus, section::BUTTONS, 0, 4);
        let cry_focused = is_focused_at(focus, section::BUTTONS, 0, 5);
        let close_focused = is_focused_at(focus, section::BUTTONS, 0, 6);
        let size = IconButtonSize::large();
        let colors = IconButtonColors {
            default_shadow: common::default_shadow(),
            ..Default::default()
        };
        let up = icon_button(
            self.arrow_icon.clone(),
            IconButtonSize {
                rotation: Some(iced::Rotation::Floating(iced::Radians::PI)),
                ..IconButtonSize::large()
            },
            None,
            &self.up_interaction,
            colors,
            Message::UpInteraction,
            up_focused,
        );
        let down = icon_button(
            self.arrow_icon.clone(),
            size,
            None,
            &self.down_interaction,
            colors,
            Message::DownInteraction,
            down_focused,
        );
        let close = icon_button(
            self.close_icon.clone(),
            size,
            None,
            &self.close_interaction,
            colors,
            Message::CloseInteraction,
            close_focused,
        );
        let info_button = secondary_button(
            "Info".to_string(),
            Message::InfoBtn,
            None,
            info_focused,
            false,
        );
        let relations_button = secondary_button(
            "Evolutions".to_string(),
            Message::RelationsBtn,
            None,
            relations_focused,
            false,
        );
        let forms_button = primary_button("Forms".to_string(), Message::FormBtn, forms_focused);
        let cry_button =
            secondary_button("Cry".to_string(), Message::CryBtn, None, cry_focused, false);
        let elements = vec![
            up,
            down,
            info_button,
            relations_button,
            forms_button,
            cry_button,
            close.into(),
        ];
        let row = action_row(elements);

        stack![
            container(
                Canvas::new(&common.scanlines)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| iced::widget::container::Style {
                background: Some(iced::Background::Color(common::colors::BACKGROUND)),
                ..Default::default()
            }),
            column![icon_row, chain_background, row].padding(8)
        ]
        .into()
    }
}
