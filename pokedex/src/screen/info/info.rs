use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::{
    elements::{
        common::{
            self, CONDENSED, CommonAssets, action_row, colors::CARD_BG, default_shadow,
            holo_header_backdrop_with, inner_shadow, primary_button, secondary_button,
        },
        icon_button::{IconButtonColors, IconButtonInteraction, IconButtonSize, icon_button},
        message_box::Metrics,
        modal::{modal, shrink_text_to_fit},
        registered_icon::{IconState, RegisteredIconWidget},
        selectable::{
            SectionShape, SelectionDirection, SelectionGrid, SelectionPosition, is_focused_at,
        },
    },
    enums::{IOAction, PokemonEntry, PokemonInfo},
    io::{self, GalleryImage},
    screen::{
        browse_pokedex::{self, browse_pokedex::PokedexBrowser},
        register::register::to_proper_case,
    },
};
use iced::{
    Alignment, Background, Color, Element, Length, Padding, Task, Theme, Vector,
    widget::{Canvas, Space, canvas, column, container, mouse_area, row, stack, svg, text},
};
use kira::sound::static_sound::StaticSoundData;
use log::{debug, error, trace, warn};
use rand::seq::IteratorRandom;

mod section {
    pub const GALLERY: usize = 0;
    pub const BUTTONS: usize = 1;
}

fn escape(
    _sections: &[SectionShape],
    section: usize,
    _row: usize,
    col: usize,
    direction: SelectionDirection,
) -> Option<SelectionPosition> {
    use SelectionDirection::*;

    let at = |section: usize, row: usize, col: usize| Some(SelectionPosition { section, row, col });

    match (section, direction) {
        // From gallery: Down leads to center button. Everything else nothing
        (s, Up) | (s, Left) | (s, Right) if s == section::GALLERY => None,
        (s, Down) if s == section::GALLERY => at(section::BUTTONS, 0, 0),

        // From button row: All up leads to gallery, left-right as normal, down is nothing
        (s, Up) if s == section::BUTTONS => at(section::GALLERY, 0, 0),
        (s, Left) if s == section::BUTTONS && col == 0 => None,
        (s, Right) if s == section::BUTTONS && col == 6 => None,
        _ => None,
    }
}

fn build_selection_grid() -> SelectionGrid {
    SelectionGrid::new(
        vec![SectionShape::grid(1, 1), SectionShape::grid(1, 7)],
        section::GALLERY,
        escape,
    )
}

#[derive(Debug, Clone)]
enum CryState {
    Idle,
    Loading,
    Loaded(StaticSoundData),
    Failed,
}

#[derive(Debug)]
pub struct Info {
    return_to: Option<Box<PokedexBrowser>>,
    current_pokemon: PokemonEntry,
    list: Vec<PokemonEntry>,
    pokemon_data: HashMap<String, PokemonInfo>,
    owned_pokemon: HashMap<String, HashSet<String>>,
    imgs_dir: String,
    // used to prevent out-of-order results
    generation: u64,
    gallery_images: HashMap<String, Vec<GalleryImage>>,

    arrow_icon: svg::Handle,
    close_icon: svg::Handle,
    missing_icon: svg::Handle,
    missingno: iced::widget::image::Handle,

    up_interaction: IconButtonInteraction,
    down_interaction: IconButtonInteraction,
    close_interaction: IconButtonInteraction,

    dex_entry_size: f32,
    dex_entry_text: String,
    name_size: f32,
    abilities_size: f32,

    type_images: Vec<iced::widget::image::Handle>,
    info_modal: svg::Handle,

    selection: SelectionGrid,

    cry: CryState,
    cry_generation: u64,
}

#[derive(Clone, Debug)]
pub enum Message {
    IOInput(IOAction),

    UpInteraction(IconButtonInteraction),
    DownInteraction(IconButtonInteraction),
    CloseInteraction(IconButtonInteraction),

    Info,
    Relations,
    Form,
    Cry,

    Browser(browse_pokedex::browse_pokedex::Message),
    OpenGallery,

    LoadImages,
    ImagesLoaded {
        generation: u64,
        key: String,
        result: Result<Vec<GalleryImage>, String>,
    },
    CryLoaded(u64, Result<StaticSoundData, String>),
}

pub enum Action {
    None,
    Run(Task<Message>),
    Return(Box<PokedexBrowser>, Task<crate::browse_pokedex::Message>),
    OpenGallery,
    OpenRelations,
    OpenForms,
    PlayCry(StaticSoundData),
}

impl Info {
    fn update_info(&mut self) {
        let key = self.current_pokemon.key.to_lowercase();

        let Some(info) = self.pokemon_data.get(&key) else {
            warn!("No data for Pokémon {:?}", self.current_pokemon.key);
            self.apply_missing_info();
            return;
        };

        // From here on, `info` is a plain &PokemonInfo.
        let dex_entry = info
            .dex_entries
            .values()
            .choose(&mut rand::rng()) // needs `use rand::seq::IteratorRandom;`
            .cloned()
            .unwrap_or_else(|| "No Pokédex entry available.".to_string());

        let avail = Metrics::content_size(iced::Size::new(620.0, 95.0), Metrics::REFERENCE);
        self.dex_entry_size =
            shrink_text_to_fit(&dex_entry, 22.0, avail.width, 10.0, 3, avail.height);
        self.dex_entry_text = dex_entry.to_string();

        self.name_size =
            shrink_text_to_fit(&self.current_pokemon.display, 16.0, 154.0, 10.0, 1, 28.0);

        let abilities = info.abilities.join(", ");
        self.abilities_size = shrink_text_to_fit(&abilities, 16.0, 200.0, 10.0, 1, 28.0);

        self.type_images = io::resolve_type_images(info.types.clone());
    }

    fn apply_missing_info(&mut self) {
        self.dex_entry_text = format!(
            "Failed to find information for Pokémon {:?}!",
            self.current_pokemon.key
        );
        let avail = Metrics::content_size(iced::Size::new(620.0, 95.0), Metrics::REFERENCE);
        self.dex_entry_size = shrink_text_to_fit(
            &self.dex_entry_text,
            22.0,
            avail.width,
            10.0,
            3,
            avail.height,
        );
        self.name_size =
            shrink_text_to_fit(&self.current_pokemon.display, 16.0, 154.0, 10.0, 1, 28.0);
        self.abilities_size = 16.0; // or whatever your default is
        self.type_images = Vec::new(); // or a "???" placeholder type image
    }

    pub fn new(
        return_to: Box<PokedexBrowser>,
        current_pokemon: PokemonEntry,
        list: Vec<PokemonEntry>,
        pokemon_data: HashMap<String, PokemonInfo>,
        owned: HashMap<String, HashSet<String>>,
        imgs_dir: String,
    ) -> (Self, Task<Message>) {
        debug!("Info opened with pokemon {:?}", current_pokemon,);

        let current_info = pokemon_data.get(&current_pokemon.key).unwrap();
        let random_index = rand::random_range(0..current_info.dex_entries.len());
        let dex_entry = current_info
            .dex_entries
            .iter()
            .nth(random_index)
            .map(|(_, v)| v.clone());

        let failure_text = format!(
            "Failed to find information for Pokémon {:?}!",
            &current_pokemon.key
        );

        let dex_entry_text = dex_entry.unwrap_or(failure_text);

        let avail = Metrics::content_size(iced::Size::new(620.0, 95.0), Metrics::REFERENCE);
        let dex_entry_size =
            shrink_text_to_fit(&dex_entry_text, 22.0, avail.width, 10.0, 3, avail.height);

        let name_size = shrink_text_to_fit(&current_pokemon.display, 16.0, 154.0, 10.0, 1, 28.0);
        let abilities = current_info.abilities.join(", ");
        let abilities_size = shrink_text_to_fit(&abilities, 16.0, 200.0, 10.0, 1, 28.0);

        let type_images = io::resolve_type_images(current_info.types.clone());

        (
            Self {
                return_to: Some(return_to),
                current_pokemon,
                list,
                pokemon_data,
                owned_pokemon: owned,
                imgs_dir,
                generation: 0,
                gallery_images: HashMap::new(),

                arrow_icon: svg::Handle::from_memory(
                    include_bytes!("../../../assets/info_screen/arrow.svg").as_slice(),
                ),
                close_icon: svg::Handle::from_memory(
                    include_bytes!("../../../assets/x.svg").as_slice(),
                ),
                info_modal: svg::Handle::from_memory(
                    include_bytes!("../../../assets/info_screen/info_modal.svg").as_slice(),
                ),
                missing_icon: svg::Handle::from_memory(
                    include_bytes!("../../../assets/info_screen/no_image.svg").as_slice(),
                ),
                missingno: iced::widget::image::Handle::from_bytes(
                    include_bytes!("../../../assets/missingno.png").as_slice(),
                ),

                up_interaction: IconButtonInteraction::default(),
                down_interaction: IconButtonInteraction::default(),
                close_interaction: IconButtonInteraction::default(),

                dex_entry_size,
                dex_entry_text: dex_entry_text.to_string(),
                name_size,
                abilities_size,

                type_images,

                selection: build_selection_grid(),

                cry: CryState::Idle,
                cry_generation: 1,
            },
            Task::done(Message::LoadImages),
        )
    }

    pub fn get_gallery_images(&self) -> Vec<GalleryImage> {
        self.gallery_images[&self.current_pokemon.key].clone()
    }

    pub fn get_imgs_dir(&self) -> PathBuf {
        Path::new(&self.imgs_dir).join(&self.current_pokemon.key)
    }

    pub fn get_pokemon_info(&self, pokemon: Option<String>) -> PokemonInfo {
        let query = pokemon
            .unwrap_or(self.current_pokemon.key.clone())
            .to_lowercase();
        self.pokemon_data.get(&query).cloned().unwrap_or_default()
    }

    pub fn get_current(&self) -> PokemonEntry {
        self.current_pokemon.clone()
    }

    pub fn get_sprite(&self, key: &str) -> Option<iced::widget::image::Handle> {
        self.return_to.as_ref().and_then(|b| b.image_cache.get(key))
    }

    pub fn load_sprites(&mut self, keys: &[String]) -> Task<Message> {
        debug!("Got call to load sprites {:?}", keys);
        match self.return_to.as_mut() {
            Some(browser) => browser.load_entries(keys).map(Message::Browser),
            None => Task::none(),
        }
    }

    fn go_to(&mut self, entry: PokemonEntry) -> Task<Message> {
        self.cancel_cry_load();
        self.current_pokemon = entry;
        self.update_info();

        let mut tasks = vec![Task::done(Message::LoadImages)];
        if let Some(browser) = self.return_to.as_mut() {
            tasks.push(
                browser
                    .load_around_entry(&self.current_pokemon)
                    .map(Message::Browser),
            );
        }

        Task::batch(tasks)
    }

    pub fn step(&mut self, delta: isize) -> Task<Message> {
        self.up_interaction = IconButtonInteraction::None;
        self.down_interaction = IconButtonInteraction::None;
        let len = self.list.len() as isize;
        let Some(index) = self.list.iter().position(|e| *e == self.current_pokemon) else {
            return Task::none();
        };
        let new_index = (index as isize + delta).rem_euclid(len) as usize;
        let entry = self.list[new_index].clone();
        self.go_to(entry)
    }

    /// Jump straight to a Pokémon by key (graph keys are lowercase).
    pub fn jump_to(&mut self, key: &str) -> Task<Message> {
        let entry = self
            .list
            .iter()
            .find(|e| e.key.eq_ignore_ascii_case(key))
            .cloned()
            // not in the list (e.g. a search filter removed it): build one
            .unwrap_or_else(|| PokemonEntry {
                key: key.to_string(),
                display: key.to_string(),
            });
        debug!("Going to {:?}", entry);
        self.go_to(entry)
    }

    fn focused_message(&self) -> Option<Message> {
        let SelectionPosition {
            section,
            row: _,
            col,
        } = self.selection.position?;

        match section {
            section::GALLERY => {
                if self
                    .gallery_images
                    .get(&self.current_pokemon.key)
                    .is_some_and(|imgs| imgs.len() > 0)
                {
                    Some(Message::OpenGallery)
                } else {
                    None
                }
            }
            section::BUTTONS => match col {
                0 => Some(Message::UpInteraction(IconButtonInteraction::Released)),
                1 => Some(Message::DownInteraction(IconButtonInteraction::Released)),
                2 => Some(Message::Info),
                3 => Some(Message::Relations),
                4 => Some(Message::Form),
                5 => Some(Message::Cry),
                6 => Some(Message::CloseInteraction(IconButtonInteraction::Released)),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn remove_gallery_image(&mut self, path: &std::path::Path) {
        if let Some(images) = self.gallery_images.get_mut(&self.current_pokemon.key) {
            images.retain(|img| *img.path != *path);
        }
    }

    // Update in-memory list so thumbnail icon will update properly in gallery.
    // Actual list will be regenerated upon page re-open
    pub fn set_thumbnail(&mut self, image: &GalleryImage) {
        let imgs = self
            .gallery_images
            .get_mut(&self.current_pokemon.key)
            .unwrap();
        for img in imgs {
            img.thumbnail = img.path == image.path;
        }
    }

    /// Call when leaving the screen / the pokemon changes. Any in-flight load
    /// becomes stale, so its result is ignored when it arrives.
    pub fn cancel_cry_load(&mut self) {
        self.cry_generation += 1;
        self.cry = CryState::Idle;
    }

    pub fn play_cry(&self) -> Task<Message> {
        Task::done(Message::Cry)
    }

    pub fn update(&mut self, msg: Message) -> Action {
        match msg {
            Message::LoadImages => {
                self.generation += 1;
                let generation = self.generation;
                let path = self.imgs_dir.clone();
                let key = self.current_pokemon.key.clone();
                if let Some(set) = self.gallery_images.get_mut(&key) {
                    set.clear();
                }

                Action::Run(Task::perform(
                    io::get_dex_images(path.into(), key.clone()),
                    move |res| Message::ImagesLoaded {
                        generation,
                        key: key.clone(),
                        result: res.map_err(|e| e.to_string()),
                    },
                ))
            }
            Message::ImagesLoaded {
                generation,
                key,
                result,
            } => {
                if generation != self.generation {
                    return Action::None; // stale
                }
                match result {
                    Ok(handles) => {
                        self.gallery_images.insert(key, handles);
                    }
                    Err(e) => error!("Failed to load images for {key}: {e}"),
                }
                Action::None
            }
            Message::IOInput(input) => match input {
                IOAction::Left => {
                    self.selection.navigate(SelectionDirection::Left);
                    Action::None
                }
                IOAction::Right => {
                    self.selection.navigate(SelectionDirection::Right);
                    Action::None
                }
                IOAction::ScrollUp => {
                    if self.selection.position.is_none() {
                        Action::Run(Task::done(Message::UpInteraction(
                            IconButtonInteraction::Released,
                        )))
                    } else {
                        self.selection.navigate(SelectionDirection::Up);
                        Action::None
                    }
                }
                IOAction::ScrollDown => {
                    if self.selection.position.is_none() {
                        Action::Run(Task::done(Message::DownInteraction(
                            IconButtonInteraction::Released,
                        )))
                    } else {
                        self.selection.navigate(SelectionDirection::Down);
                        Action::None
                    }
                }
                IOAction::Select => match self.focused_message() {
                    Some(message) => self.update(message),
                    None => Action::None,
                },
            },
            Message::UpInteraction(i) => {
                if i == IconButtonInteraction::Released {
                    self.up_interaction = IconButtonInteraction::Hovered;
                    return Action::Run(self.step(1));
                }
                self.up_interaction = i;
                Action::None
            }
            Message::DownInteraction(i) => {
                if i == IconButtonInteraction::Released {
                    self.down_interaction = IconButtonInteraction::Hovered;
                    return Action::Run(self.step(-1));
                }
                self.down_interaction = i;
                Action::None
            }
            Message::CloseInteraction(i) => {
                if i == IconButtonInteraction::Released {
                    self.close_interaction = IconButtonInteraction::Hovered;
                    match self.return_to.take() {
                        Some(mut browser) => {
                            let task = browser.jump_to_entry(self.current_pokemon.clone());
                            Action::Return(browser, task)
                        }
                        None => Action::None,
                    }
                } else {
                    self.close_interaction = i;
                    Action::None
                }
            }
            Message::Info => Action::None,
            Message::Relations => Action::OpenRelations,
            Message::Form => Action::OpenForms,
            Message::Cry => {
                match &self.cry {
                    CryState::Loaded(sound) => Action::PlayCry(sound.clone()),
                    CryState::Loading => Action::None, // already in flight
                    CryState::Idle | CryState::Failed => {
                        self.cry = CryState::Loading;
                        self.cry_generation += 1;
                        let generation = self.cry_generation;
                        let path = io::get_cry_path(&self.current_pokemon.key);

                        Action::Run(Task::perform(
                            async move {
                                tokio::task::spawn_blocking(move || {
                                    StaticSoundData::from_file(path).map_err(|e| e.to_string())
                                })
                                .await
                                .map_err(|e| e.to_string())
                                .and_then(|r| r)
                            },
                            move |result| Message::CryLoaded(generation, result),
                        ))
                    }
                }
            }
            Message::CryLoaded(generation, result) => {
                // stale: cancelled or superseded while loading
                if generation != self.cry_generation {
                    trace!("Wrong generation, not loading");
                    return Action::None;
                }
                match result {
                    Ok(sound) => {
                        self.cry = CryState::Loaded(sound.clone());
                        Action::PlayCry(sound)
                    }
                    Err(_err) => {
                        warn!("Failed to play cry with error {_err}");
                        self.cry = CryState::Failed;
                        Action::None
                    }
                }
            }
            Message::Browser(m) => match self.return_to.as_mut() {
                Some(browser) => {
                    let task = browser.update_background(m);
                    Action::Run(task.map(Message::Browser))
                }
                None => Action::None,
            },
            Message::OpenGallery => match self.gallery_images.get(&self.current_pokemon.key) {
                Some(set) => {
                    if set.len() > 0 {
                        return Action::OpenGallery;
                    }
                    Action::None
                }
                None => Action::None,
            },
        }
    }

    pub fn top_view<'a>(&'a self, common: &'a CommonAssets) -> Element<'a, Message> {
        const FONT_SIZE: f32 = 16.0;

        // get pokedex entry. by this point, we know it exists, so unwrap
        let desc_text = text(self.dex_entry_text.clone())
            .size(self.dex_entry_size)
            .font(CONDENSED)
            .width(iced::Fill)
            .color(Color::BLACK);

        let description_overlay = container(modal(
            None,
            container(
                desc_text
                    .font(CONDENSED)
                    .color(Color::BLACK)
                    .align_x(iced::alignment::Horizontal::Left),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(iced::Alignment::Center)
            .into(),
            vec![],
            600.0,
            110.0,
            Metrics {
                inset: Vector::new(15.0, 7.0),
                ..Metrics::REFERENCE
            },
            None,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::Center)
        .align_y(iced::Bottom)
        .padding(iced::Padding {
            bottom: 20.0,
            ..iced::Padding::ZERO
        });

        let mut contents = column![
            Space::new()
                .width(Length::Fill)
                .height(Length::FillPortion(1)),
        ]
        .spacing(1)
        .padding(5);

        let key = &self.current_pokemon.key.to_lowercase();

        // sprite
        let image = self.return_to.as_ref().and_then(|b| b.image_cache.get(key));

        let handle = match image {
            Some(h) => h,
            None => self.missingno.clone(),
        };
        let thumb: Element<_> = iced::widget::Image::new(handle)
            .width(Length::Fill)
            .scale(0.85_f32)
            .into();

        // ============info box=================
        let info = self.pokemon_data.get(key).unwrap();

        // Owned indicator
        let is_owned = self.owned_pokemon.contains_key(key);
        let state = if is_owned {
            IconState::Registered
        } else {
            IconState::Unregistered
        };
        let shape = RegisteredIconWidget::new(state, 1.0);
        let item_container = container(
            canvas::Canvas::new(shape)
                .width(Length::Fixed(20.0))
                .height(Length::Fixed(20.0)),
        );

        // name and number
        let number = info.number.clone();
        let pokemon_name = to_proper_case(&self.current_pokemon.display);

        let top_section = container(
            row![
                item_container,
                // Number is always going to be 4 digits, give it a fixed width
                container(
                    text(number)
                        .font(CONDENSED)
                        .size(FONT_SIZE)
                        .color(Color::BLACK)
                )
                .width(Length::Fixed(60.0))
                .align_x(iced::Alignment::Start),
                // Take all remaining space and centers the text
                container(
                    text(pokemon_name)
                        .font(CONDENSED)
                        .color(Color::BLACK)
                        .size(self.name_size) // Disallow names with spaces from overflowing to next line
                        .wrapping(iced::widget::text::Wrapping::None)
                )
                .width(Length::Fill)
                .align_y(iced::alignment::Vertical::Top)
                .align_x(iced::alignment::Horizontal::Left),
                // Duplicate the number container on the right for visual balance but keep it empty
                Space::new().width(Length::Fixed(60.0)),
            ]
            .spacing(10.0)
            .align_y(iced::alignment::Vertical::Center)
            .padding(iced::Padding::new(0.0).top(10.0)),
        )
        .width(Length::Fill)
        .height(Length::Fixed(35.0))
        .padding(iced::Padding {
            top: 0.0,
            left: 6.0,
            right: 6.0,
            bottom: 0.0,
        })
        .style(move |_: &Theme| container::Style {
            background: Some(Background::Color(CARD_BG)),
            ..Default::default()
        });

        // species and type images
        let species = info.species.clone();

        // Create images from handles, spacing them apart if necessary
        let image_row = iced::widget::Row::with_children(
            self.type_images
                .iter()
                .map(|handle| {
                    iced::widget::image(handle.clone())
                        .width(Length::Fixed(48.0))
                        .height(Length::Fixed(48.0))
                        .into()
                })
                .collect::<Vec<Element<Message>>>(),
        )
        .spacing(10)
        .align_y(iced::Alignment::Center);

        let middle_section = column![
            container(
                text(species)
                    .size(FONT_SIZE)
                    .width(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Left)
                    .font(CONDENSED)
                    .color(Color::BLACK),
            )
            .width(Length::Fill)
            .padding(4),
            container(image_row)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        ]
        .spacing(8)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fixed(58.0));

        // height and weight
        let height = info.height.raw.clone();
        let weight = info.weight.raw.clone();
        let abilities = info.abilities.join(", ");

        // Distance from a line box's bottom edge to its baseline, as a fraction of font size.
        // Depends on the font's metrics and line height; ~0.25 for CONDENSED at the default
        // 1.3 line height is a starting guess, so tune it by eye.
        const BASELINE_RATIO: f32 = 0.15;

        let max_size = FONT_SIZE.max(self.abilities_size);
        let lift = |size: f32| (max_size - size) * BASELINE_RATIO;

        let bottom_section = column![
            // height row
            container(
                container(
                    row![
                        text("HT")
                            .size(FONT_SIZE)
                            .font(CONDENSED)
                            .color(Color::BLACK),
                        Space::new().width(Length::Fill),
                        text(height)
                            .size(FONT_SIZE)
                            .font(CONDENSED)
                            .color(Color::BLACK),
                    ]
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(Padding {
                    top: -5.0,
                    bottom: 2.0,
                    left: 0.0,
                    right: 0.0,
                })
                .style(move |_| container::Style {
                    background: Some(Background::Color(CARD_BG)),
                    border: iced::Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 7.0.into(),
                    },
                    ..Default::default()
                }),
            )
            .width(Length::Fill)
            .height(Length::Fixed(8.0))
            .align_y(Alignment::Center),
            // weight row
            container(
                container(
                    row![
                        text("WT")
                            .size(FONT_SIZE)
                            .font(CONDENSED)
                            .color(Color::BLACK),
                        Space::new().width(Length::Fill),
                        text(weight)
                            .size(FONT_SIZE)
                            .font(CONDENSED)
                            .color(Color::BLACK),
                    ]
                    .align_y(Alignment::Start),
                )
                .width(Length::Fill)
                .padding(Padding {
                    top: -5.0,
                    bottom: 0.0,
                    left: 0.0,
                    right: 0.0,
                })
                .style(move |_| container::Style {
                    background: Some(Background::Color(CARD_BG)),
                    border: iced::Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 7.0.into(),
                    },
                    ..Default::default()
                }),
            )
            .width(Length::Fill)
            .height(Length::Fixed(8.0))
            .align_y(Alignment::Start),
            // abilities row
            container(
                container(
                    row![
                        container(
                            text("AB")
                                .size(FONT_SIZE)
                                .font(CONDENSED)
                                .color(Color::BLACK)
                        )
                        .padding(Padding {
                            bottom: lift(FONT_SIZE),
                            ..Default::default()
                        }),
                        Space::new().width(Length::Fill),
                        container(
                            text(abilities)
                                .size(self.abilities_size)
                                .font(CONDENSED)
                                .color(Color::BLACK)
                        )
                        .padding(Padding {
                            top: lift(self.abilities_size),
                            ..Default::default()
                        }),
                    ]
                    .align_y(Alignment::End),
                )
                .width(Length::Fill)
                .padding(Padding {
                    top: -5.0,
                    bottom: 6.0,
                    ..iced::Padding::ZERO
                }),
            )
            .width(Length::Fill)
            .height(Length::Fixed(8.0))
            .align_y(Alignment::Start),
        ]
        .spacing(12)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(iced::Padding {
            top: 16.0,
            left: 6.0,
            right: 6.0,
            bottom: 0.0,
        });

        let modal_body = column![top_section, middle_section, bottom_section]
            .spacing(8)
            .width(Length::Fill)
            .height(Length::Fill);

        contents = contents.push(
            row![
                container(thumb)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
                container(modal(
                    None,
                    modal_body.into(),
                    vec![],
                    250.0,
                    185.0,
                    Metrics {
                        margin: Vector::new(0.0, 0.0),
                        ..Metrics::REFERENCE
                    },
                    None
                ))
                .padding(iced::Padding {
                    top: 70.0,
                    ..iced::Padding::ZERO
                })
            ]
            .height(Length::Fixed(400.0))
            .spacing(70.0)
            .padding(iced::Padding {
                bottom: 120.0,
                right: 20.0,
                ..iced::Padding::ZERO
            }),
        );

        stack![
            holo_header_backdrop_with(common, &self.info_modal, "Pokémon Info", ""),
            contents,
            description_overlay
        ]
        .into()
    }

    pub fn bottom_view<'a>(&'a self, common: &'a CommonAssets) -> Element<'a, Message> {
        let font = common::CONDENSED;
        let focus: Option<SelectionPosition> = self.selection.position();
        const FOCUS_W: f32 = 4.0;
        let key = &self.current_pokemon.key.to_lowercase();

        // ======================= gallery ========================
        let count = self.gallery_images.get(key).map_or(0, Vec::len);
        let count_str: String = format!("[{}]", count);
        let thumb: Element<_> = self
            .gallery_images
            .get(key)
            .and_then(|images| {
                images
                    .iter()
                    .find(|image| image.thumbnail)
                    .or_else(|| images.first())
            })
            .map_or_else(
                || svg(self.missing_icon.clone()).into(),
                |image| {
                    let img_width = 400.0;
                    container(
                        iced::widget::Image::new(image.handle.clone())
                            .width(Length::Fixed(img_width))
                            .height(Length::Fixed(img_width * (3.0 / 4.0)))
                            .border_radius(20.0)
                            .content_fit(iced::ContentFit::Fill),
                    )
                    .into()
                },
            );
        let border_color = if focus.is_some_and(|selection| selection.section == section::GALLERY) {
            common::colors::PRIMARY_FOCUS
        } else {
            Color::TRANSPARENT
        };
        let gallery = mouse_area(
            container(
                column![
                    row![
                        text!("Gallery")
                            .color(iced::Color::WHITE)
                            .size(24.0)
                            .font(iced::Font {
                                weight: iced::font::Weight::Bold,
                                ..iced::Font::default()
                            }),
                        text!("{}", count_str)
                            .color(iced::Color::WHITE)
                            .size(24.0)
                            .font(font)
                            .width(Length::Fill)
                            .align_x(Alignment::End)
                    ]
                    .width(Length::Fill)
                    .padding(iced::Padding::new(20.0).top(10.0).bottom(5.0)),
                    container(thumb).center(Length::Fill)
                ]
                .width(Length::Fill),
            )
            .width(Length::Fixed(430.0))
            .height(Length::Fixed(360.0))
            .style(|_: &Theme| container::Style {
                background: Some(iced::Background::Color(Color::from_rgb8(33, 129, 228))),
                border: iced::Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: 20.0.into(),
                },
                ..Default::default()
            }),
        )
        .on_press(Message::OpenGallery);

        let focus_ring = container(inner_shadow(
            gallery,
            20.0,
            8,
            Color::from_rgba(0.0, 0.0, 0.0, 0.06),
        ))
        .padding(FOCUS_W) // keeps the ring outside the card instead of under it
        .style(move |_: &Theme| container::Style {
            border: iced::Border {
                color: border_color,
                width: FOCUS_W,
                radius: (20.0 + FOCUS_W).into(), // concentric with the card's 20px radius
            },
            ..Default::default()
        });

        // ====================== button row ======================
        let up_focused = is_focused_at(focus, section::BUTTONS, 0, 0);
        let down_focused = is_focused_at(focus, section::BUTTONS, 0, 1);
        let info_focused = is_focused_at(focus, section::BUTTONS, 0, 2);
        let relations_focused = is_focused_at(focus, section::BUTTONS, 0, 3);
        let forms_focused = is_focused_at(focus, section::BUTTONS, 0, 4);
        let cry_focused = is_focused_at(focus, section::BUTTONS, 0, 5);
        let close_focused = is_focused_at(focus, section::BUTTONS, 0, 6);

        let size = IconButtonSize::large();
        let colors = IconButtonColors {
            default_shadow: default_shadow(),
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
        let info_button = primary_button("Info".to_string(), Message::Info, info_focused);
        let relations_button = secondary_button(
            "Evolutions".to_string(),
            Message::Relations,
            None,
            relations_focused,
            false,
        );
        let forms_button = secondary_button(
            "Forms".to_string(),
            Message::Form,
            None,
            forms_focused,
            false,
        );
        let cry_button =
            secondary_button("Cry".to_string(), Message::Cry, None, cry_focused, false);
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
                    .height(Length::Fill)
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| iced::widget::container::Style {
                background: Some(iced::Background::Color(Color::from_rgb8(140, 213, 229))),
                ..Default::default()
            }),
            column![
                container(focus_ring)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .height(Length::Fill),
                row,
            ]
            .width(Length::Fill)
            .height(Length::Fill)
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }
}
