mod elements;
mod enums;
mod io;
mod ml;
mod screen;

use flexi_logger::{self, Cleanup, Criterion, FileSpec, Logger, Naming, WriteMode};
use gstreamer::glib::num_processors;
use iced::event::Status;
use iced::keyboard::Event::KeyPressed;
use iced::keyboard::Key;
use iced::keyboard::key::Named;
use iced::widget::image::Handle;
use include_assets::{NamedArchive, include_dir};
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
use kira::{AudioManager, AudioManagerSettings, DefaultBackend, Tween};
use log::{debug, error, trace, warn};
use screen::Screen;
use screen::home::home;

use iced::widget::{button, column, space, svg};
use iced::window::{self};
use iced::{Center, Element, Event, Fill, Subscription, Task, event};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use crate::elements::common::CommonAssets;
use crate::elements::gstreamer_stream::VideoFrame;
use crate::enums::{IOAction, PokedexConfig, PokemonEntry};
use crate::screen::browse_pokedex::browse_pokedex::{self, PokedexBrowser};
use crate::screen::browse_pokedex::filter_predicate::RangeOriginator;
use crate::screen::filter::{filter, slider};
use crate::screen::info::{forms, gallery, info, relations};
use crate::screen::register::register;

fn main() -> iced::Result {
    rayon::ThreadPoolBuilder::new()
        .num_threads((num_processors() as usize).saturating_sub(2)) // leave 2 cores for iced + OS
        .build_global()
        .unwrap();

    let filter_string = "warn, pokedex=trace";

    let logger_result = Logger::try_with_str(filter_string)
        .unwrap() // This unwrap is usually safe as it only parses the string
        .log_to_file(FileSpec::default().directory("logs"))
        .duplicate_to_stdout(flexi_logger::Duplicate::All)
        .write_mode(WriteMode::Direct)
        .rotate(
            Criterion::Age(flexi_logger::Age::Day), // create a new file daily
            Naming::Timestamps,
            Cleanup::KeepLogFiles(7), // keep at most a week's worth
        )
        .start();

    match logger_result {
        Ok(_logger_handle) => {
            log::info!("Logger initialized successfully!");
        }
        Err(e) => {
            // Let the program start, just won't have logs
            eprintln!(
                "WARNING: Logger failed to start. Continuing without file logging. Error: {}",
                e
            );
        }
    }

    iced::daemon(App::new, App::update, App::view)
        .subscription(App::subscription)
        .font(include_bytes!("../assets/OpenSans-Light.ttf"))
        .font(include_bytes!("../assets/OpenSans_Condensed-Semibold.ttf"))
        .antialiasing(true)
        .run()
}

#[derive(Debug, Clone)]
pub enum PokedexError {
    ConfigNotFound,
    MalformedConfig(String),
    PokedexNotFound(String),
    MalformedPokedex(String),
    AssetsNotFound(String),
    FatalError(String),
    ModelNotFound(String),
    ModelError(String),
    ClassesNotFound(String),
    MalformedClasses(String),
    UpdateDexFailure(String),
    SaveDexImgError(String),
}

impl std::error::Error for PokedexError {}

impl std::fmt::Display for PokedexError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            PokedexError::ConfigNotFound => write!(
                f,
                "Could not find config next to executable. Please place it in the same directory with name \"pokedex_settings.yaml\""
            ),
            PokedexError::MalformedConfig(e) => write!(f, "Configuration is invalid: {}", e),
            PokedexError::PokedexNotFound(dir) => {
                write!(f, "Could not find pokedex JSON at {}", dir)
            }
            PokedexError::MalformedPokedex(e) => write!(f, "Could not parse Pokedex JSON: {}", e),
            PokedexError::AssetsNotFound(dir) => write!(f, "Could not find assets dir at {}", dir),
            PokedexError::FatalError(e) => {
                write!(f, "Fatal error! Operation cannot proceed: {}", e)
            }
            PokedexError::ModelNotFound(dir) => write!(f, "Could not find model {}", dir),
            PokedexError::ModelError(e) => write!(f, "Error loading model: {}", e),
            PokedexError::ClassesNotFound(dir) => {
                write!(f, "Could not find list of Pokemon names at {}", dir)
            }
            PokedexError::MalformedClasses(e) => {
                write!(f, "Could not parse Pokemon classes list: {}", e)
            }
            PokedexError::UpdateDexFailure(e) => {
                write!(f, "Error updating pokedex: {}", e)
            }
            PokedexError::SaveDexImgError(e) => {
                write!(f, "Failed to save image to local dex: {}", e)
            }
        }
    }
}

struct App {
    windows: Option<BTreeMap<window::Id, WindowType>>,
    screen: Screen,
    bottom_handle: iced::widget::image::Handle,

    error: Option<PokedexError>,
    config: Option<Arc<PokedexConfig>>,
    common: elements::common::CommonAssets,

    last_tick: Instant,

    audio_manager: Option<AudioManager>,
    sound_effects: Vec<StaticSoundData>,
    cry_handle: Option<StaticSoundHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowType {
    TopScreen,
    BottomScreen,
}

pub fn listen() -> Subscription<IOAction> {
    event::listen_with(|event, status, _| match (event, status) {
        (
            Event::Keyboard(KeyPressed {
                key: Key::Named(Named::ArrowUp),
                ..
            }),
            Status::Ignored,
        ) => Some(IOAction::ScrollUp),
        (
            Event::Keyboard(KeyPressed {
                key: Key::Named(Named::ArrowDown),
                ..
            }),
            Status::Ignored,
        ) => Some(IOAction::ScrollDown),
        (
            Event::Keyboard(KeyPressed {
                key: Key::Named(Named::ArrowLeft),
                ..
            }),
            Status::Ignored,
        ) => Some(IOAction::Left),
        (
            Event::Keyboard(KeyPressed {
                key: Key::Named(Named::ArrowRight),
                ..
            }),
            Status::Ignored,
        ) => Some(IOAction::Right),
        (
            Event::Keyboard(KeyPressed {
                key: Key::Named(Named::Enter),
                ..
            }),
            Status::Ignored,
        ) => Some(IOAction::Select),
        _ => None,
    })
}

#[derive(Debug, Clone)]
enum Message {
    Init,
    #[allow(unused)]
    WindowOpened(window::Id),

    Home(home::Message),
    Register(register::Message),
    PokedexBrowser(browse_pokedex::Message),
    Filter(filter::Message),
    Slider(slider::Message),
    Info(info::Message),
    Gallery(gallery::Message),
    Relations(relations::Message),
    Forms(forms::Message),

    OpenHome,
    OpenRegister(Arc<VideoFrame>),
    OpenSlider(RangeOriginator),
    OpenPokedexBrowser,
    OpenFilter,
    OpenInfo(PokemonEntry, Vec<PokemonEntry>),
    OpenInfoFromRegister(String),
    OpenGallery,
    OpenRelations,
    OpenForms,

    IOInput(IOAction),
    Tick(Instant),
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let pokeball_handle =
            Handle::from_bytes(include_bytes!("../assets/background.png").as_slice());
        let filter_modal = svg::Handle::from_memory(
            include_bytes!("../assets/browse_screen/filter_modal.svg").as_slice(),
        );
        (
            Self {
                screen: Screen::Loading,
                windows: None,
                bottom_handle: Handle::from_bytes(
                    include_bytes!("../assets/bottom_screen.png").as_slice(),
                ),

                error: None,
                config: None,
                common: CommonAssets::new(pokeball_handle, filter_modal),

                last_tick: Instant::now(),

                audio_manager: AudioManager::<DefaultBackend>::new(AudioManagerSettings::default())
                    .ok(),
                sound_effects: Vec::new(),
                cry_handle: None,
            },
            Task::done(Message::Init),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick(now) => {
                let dt = now - self.last_tick;
                self.last_tick = now;
                self.common.scanlines.tick(dt);
                Task::none()
            }
            Message::Init => self.load_files(),
            Message::WindowOpened(_) => {
                if self.error.is_none() {
                    return self.open_home();
                }
                Task::none()
            }
            Message::Home(message) => {
                let Screen::Home(home) = &mut self.screen else {
                    return Task::none();
                };
                Self::handle_home_action(home.update(message))
            }
            Message::OpenHome => self.open_home(),
            Message::Register(message) => {
                let Screen::Register(register) = &mut self.screen else {
                    return Task::none();
                };
                Self::handle_register_action(register.update(message))
            }
            Message::PokedexBrowser(message) => {
                let Screen::PokedexBrowser(browser) = &mut self.screen else {
                    return Task::none();
                };
                Self::handle_browser_action(browser.update(message))
            }
            Message::Filter(message) => {
                let Screen::Filter(filter) = &mut self.screen else {
                    return Task::none();
                };
                let action = filter.update(message);
                self.handle_filter_action(action)
            }
            Message::Slider(message) => {
                let Screen::Slider(slider) = &mut self.screen else {
                    return Task::none();
                };
                let action = slider.update(message);
                self.handle_slider_action(action)
            }
            Message::Info(message) => {
                let Screen::Info(info) = &mut self.screen else {
                    return Task::none();
                };
                let action = info.update(message);
                self.handle_info_action(action)
            }
            Message::Gallery(message) => {
                let Screen::Gallery(gallery) = &mut self.screen else {
                    return Task::none();
                };
                let action = gallery.update(message);
                self.handle_gallery_action(action)
            }
            Message::Relations(message) => {
                let Screen::Relations(relations) = &mut self.screen else {
                    return Task::none();
                };
                let action = relations.update(message);
                self.handle_relations_action(action)
            }
            Message::Forms(message) => {
                let Screen::Forms(forms) = &mut self.screen else {
                    return Task::none();
                };
                let action = forms.update(message);
                self.handle_forms_action(action)
            }
            Message::IOInput(action) => match &mut self.screen {
                Screen::Home(home) => {
                    Self::handle_home_action(home.update(home::Message::IOInput(action)))
                }
                Screen::Register(_) => Task::none(),
                Screen::PokedexBrowser(browser) => Self::handle_browser_action(
                    browser.update(browse_pokedex::Message::IOInput(action)),
                ),
                Screen::Filter(filter) => {
                    let action = filter.update(filter::Message::IOInput(action));
                    self.handle_filter_action(action)
                }
                Screen::Loading => Task::none(),
                Screen::Slider(slider) => {
                    let action = slider.update(slider::Message::IOInput(action));
                    self.handle_slider_action(action)
                }
                Screen::Info(info) => {
                    let action = info.update(info::Message::IOInput(action));
                    self.handle_info_action(action)
                }
                Screen::Gallery(gallery) => {
                    let action = gallery.update(gallery::Message::IOInput(action));
                    self.handle_gallery_action(action)
                }
                Screen::Relations(relations) => {
                    let action = relations.update(relations::Message::IOInput(action));
                    self.handle_relations_action(action)
                }
                Screen::Forms(forms) => {
                    let action = forms.update(forms::Message::IOInput(action));
                    self.handle_forms_action(action)
                }
            },
            Message::OpenRegister(result) => self.open_register(result),
            Message::OpenPokedexBrowser => self.open_browser(),
            Message::OpenFilter => self.open_filter(),
            Message::OpenSlider(originator) => self.open_slider(originator),
            Message::OpenInfo(selected, list) => self.open_info(selected, list),
            Message::OpenInfoFromRegister(name) => self.open_info_from_register(name),
            Message::OpenGallery => self.open_gallery(),
            Message::OpenRelations => self.open_relations(),
            Message::OpenForms => self.open_forms(),
        }
    }

    fn handle_home_action(action: home::Action) -> Task<Message> {
        match action {
            home::Action::None => Task::none(),
            home::Action::Register(result) => Task::done(Message::OpenRegister(result)),
            home::Action::Run(task) => task.map(Message::Home),
            home::Action::RedrawWindows => Task::none(),
            home::Action::BrowsePokedex => Task::done(Message::OpenPokedexBrowser),
        }
    }

    fn handle_register_action(action: register::Action) -> Task<Message> {
        match action {
            register::Action::None => Task::none(),
            register::Action::GoHome => Task::done(Message::OpenHome),
            register::Action::Run(task) => task.map(Message::Register),
            register::Action::OpenPokedex => Task::done(Message::OpenPokedexBrowser),
            register::Action::OpenInfo(name) => Task::done(Message::OpenInfoFromRegister(name)),
        }
    }

    fn handle_browser_action(action: browse_pokedex::Action) -> Task<Message> {
        match action {
            browse_pokedex::Action::None => Task::none(),
            browse_pokedex::Action::GoHome => Task::done(Message::OpenHome),
            browse_pokedex::Action::Run(task) => task.map(Message::PokedexBrowser),
            browse_pokedex::Action::OpenFilter => Task::done(Message::OpenFilter),
            browse_pokedex::Action::OpenInfo(selected, pokemon_list) => {
                Task::done(Message::OpenInfo(selected, pokemon_list))
            }
        }
    }

    fn handle_filter_action(&mut self, action: filter::Action) -> Task<Message> {
        match action {
            filter::Action::None => Task::none(),
            filter::Action::Run(task) => task.map(Message::Filter),
            filter::Action::Return(browser, task) => {
                self.screen = Screen::PokedexBrowser(*browser);
                task.map(Message::PokedexBrowser)
            }
            filter::Action::OpenSlider(originator) => Task::done(Message::OpenSlider(originator)),
        }
    }

    fn handle_slider_action(&mut self, action: slider::Action) -> Task<Message> {
        match action {
            slider::Action::None => Task::none(),
            slider::Action::ReturnToFilter(filter) => {
                self.screen = Screen::Filter(*filter);
                Task::none()
            }
        }
    }

    fn play_cry(&mut self, sound: StaticSoundData) -> Task<Message> {
        if let Some(manager) = self.audio_manager.as_mut() {
            // Cancel any currently playing cries
            if let Some(prev) = self.cry_handle.as_mut() {
                debug!("Cancelling playing cry");
                prev.stop(Tween::default());
            }

            debug!("Playing cry from main");
            self.cry_handle = manager.play(sound).ok();
        }
        Task::none()
    }

    fn handle_info_action(&mut self, action: info::Action) -> Task<Message> {
        match action {
            info::Action::None => Task::none(),
            info::Action::Return(browser, task) => {
                self.screen = Screen::PokedexBrowser(*browser);
                task.map(Message::PokedexBrowser)
            }
            info::Action::Run(task) => task.map(Message::Info),
            info::Action::OpenGallery => Task::done(Message::OpenGallery),
            info::Action::OpenRelations => Task::done(Message::OpenRelations),
            info::Action::OpenForms => Task::done(Message::OpenForms),
            info::Action::PlayCry(sound) => self.play_cry(sound),
        }
    }

    fn handle_gallery_action(&mut self, action: gallery::Action) -> Task<Message> {
        match action {
            gallery::Action::None => Task::none(),
            gallery::Action::Return(info, task) => {
                self.screen = Screen::Info(*info);
                task.map(Message::Info)
            }
            gallery::Action::Run(task) => task.map(Message::Gallery),
        }
    }

    fn handle_relations_action(&mut self, action: relations::Action) -> Task<Message> {
        match action {
            relations::Action::None => Task::none(),
            relations::Action::Return(info, task) => {
                self.screen = Screen::Info(*info);
                task.map(Message::Info)
            }
            relations::Action::Run(task) => task.map(Message::Relations),
            relations::Action::OpenForms => Task::done(Message::OpenForms),
            relations::Action::PlayCry(sound) => self.play_cry(sound),
        }
    }

    fn handle_forms_action(&mut self, action: forms::Action) -> Task<Message> {
        match action {
            forms::Action::None => Task::none(),
            forms::Action::Return(info, task) => {
                self.screen = Screen::Info(*info);
                task.map(Message::Info)
            }
            forms::Action::Run(task) => task.map(Message::Forms),
            forms::Action::OpenRelations => Task::done(Message::OpenRelations),
            forms::Action::PlayCry(sound) => self.play_cry(sound),
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let screen_sub = match &self.screen {
            Screen::Home(home) => home.subscription().map(Message::Home),
            Screen::Register(register) => register.subscription().map(Message::Register),
            Screen::PokedexBrowser(browser) => browser.subscription().map(Message::PokedexBrowser),
            _ => Subscription::none(),
        };

        Subscription::batch([
            screen_sub,
            window::frames().map(Message::Tick),
            listen().map(Message::IOInput),
        ])
    }

    fn load_files(&mut self) -> Task<Message> {
        let (top_id, open) = window::open(window::Settings {
            size: (640, 480).into(),
            position: window::Position::Specific(iced::Point::new(300.0, 200.0)),
            resizable: false,
            decorations: false,
            ..window::Settings::default()
        });

        let (bottom_id, open_second) = window::open(window::Settings {
            size: (640, 480).into(),
            position: window::Position::Specific(iced::Point::new(1000.0, 200.0)),
            resizable: false,
            decorations: false,
            ..window::Settings::default()
        });

        self.windows = Some(BTreeMap::from([
            (top_id, WindowType::TopScreen),
            (bottom_id, WindowType::BottomScreen),
        ]));

        match io::validate_config() {
            Ok(cfg) => {
                self.config = Some(Arc::new(cfg));
            }
            Err(e) => {
                error!("{}", &e);
                self.error = Some(e);
            }
        }

        if self.audio_manager.is_none() {
            warn!("Could not load audio manager! Proceeding without sound.");
        } else {
            trace!("Loaded audio manager successfully.");
        }
        // TODO: load sfx

        Task::batch([
            open.map(Message::WindowOpened),
            open_second.map(Message::WindowOpened),
        ])
    }

    fn open_home(&mut self) -> Task<Message> {
        // If we get here, config should be loaded successfully
        let (home, task) = home::Home::new(self.bottom_handle.clone());
        self.screen = Screen::Home(home);
        task.map(Message::Home)
    }

    fn open_register(&mut self, result: Arc<VideoFrame>) -> Task<Message> {
        let (reg, task) = register::Register::new(
            Arc::clone(self.config.as_ref().unwrap()),
            result,
            self.bottom_handle.clone(),
        );
        self.screen = Screen::Register(reg);
        task.map(Message::Register)
    }

    fn build_browser(&mut self) -> (PokedexBrowser, Task<browse_pokedex::Message>) {
        browse_pokedex::PokedexBrowser::new(
            Arc::clone(self.config.as_ref().unwrap()),
            self.config.as_ref().unwrap().pokedex_json.clone(),
            self.config.as_ref().unwrap().local_dex.borrow().clone(),
        )
    }

    fn open_browser(&mut self) -> Task<Message> {
        let (browser, task) = self.build_browser();
        self.screen = Screen::PokedexBrowser(browser);
        task.map(Message::PokedexBrowser)
    }

    fn open_filter(&mut self) -> Task<Message> {
        let Screen::PokedexBrowser(browser) = std::mem::replace(&mut self.screen, Screen::Loading)
        else {
            // put it back if it wasn't actually the browser screen
            return Task::none();
        };
        let (filter, task) = filter::Filter::new(Box::new(browser));
        self.screen = Screen::Filter(filter);
        task.map(Message::Filter)
    }

    fn open_slider(&mut self, originator: RangeOriginator) -> Task<Message> {
        let Screen::Filter(filter) = std::mem::replace(&mut self.screen, Screen::Loading) else {
            return Task::none();
        };
        let (slider, task) = slider::RangeSliderScreen::new(Box::new(filter), originator);
        self.screen = Screen::Slider(slider);
        task.map(Message::Slider)
    }

    fn open_gallery(&mut self) -> Task<Message> {
        let Screen::Info(info) = std::mem::replace(&mut self.screen, Screen::Loading) else {
            return Task::none();
        };
        let (gallery, task) = gallery::Gallery::new(Box::new(info));
        self.screen = Screen::Gallery(gallery);
        task.map(Message::Gallery)
    }

    fn open_relations(&mut self) -> Task<Message> {
        let info = match std::mem::replace(&mut self.screen, Screen::Loading) {
            Screen::Info(info) => Box::new(info),
            Screen::Forms(mut rel) => match rel.return_to.take() {
                Some(info) => info,
                None => {
                    self.screen = Screen::Forms(rel);
                    warn!("Failed to get info screen from forms");
                    return Task::none();
                }
            },
            other => {
                self.screen = other;
                warn!("Other screen set");
                return Task::none();
            }
        };
        debug!("Setting screen to relations");
        let (relations, task) = relations::Relations::new(info);
        self.screen = Screen::Relations(relations);
        task.map(Message::Relations)
    }

    fn open_forms(&mut self) -> Task<Message> {
        let info = match std::mem::replace(&mut self.screen, Screen::Loading) {
            Screen::Info(info) => Box::new(info),
            Screen::Relations(mut rel) => match rel.return_to.take() {
                Some(info) => info,
                None => {
                    self.screen = Screen::Relations(rel);
                    warn!("Failed to get info screen from relations");
                    return Task::none();
                }
            },
            other => {
                self.screen = other;
                warn!("Other screen set");
                return Task::none();
            }
        };
        debug!("Setting screen to forms");
        let form_loc = self.config.as_ref().unwrap().form_location.clone();
        let (forms, task) = forms::Forms::new(info, form_loc);
        self.screen = Screen::Forms(forms);
        task.map(Message::Forms)
    }

    fn open_info(&mut self, selected: PokemonEntry, list: Vec<PokemonEntry>) -> Task<Message> {
        let Screen::PokedexBrowser(browser) = std::mem::replace(&mut self.screen, Screen::Loading)
        else {
            return Task::none();
        };
        let (info, task) = info::Info::new(
            Box::new(browser),
            selected,
            list,
            self.config.as_ref().unwrap().pokedex_json.clone(),
            self.config.as_ref().unwrap().local_dex.borrow().clone(),
            self.config.as_ref().unwrap().saved_imgs_dir.clone(),
        );
        self.screen = Screen::Info(info);
        task.map(Message::Info)
    }

    fn open_info_from_register(&mut self, name: String) -> Task<Message> {
        let (mut browser, _load) = self.build_browser();
        let pokemon_data = self.config.as_ref().unwrap().pokedex_json.clone();
        let owned_pokemon: HashMap<String, HashSet<String>> =
            self.config.as_ref().unwrap().local_dex.borrow().clone();
        let display = pokemon_data
            .get(&name)
            .and_then(|d| {
                if owned_pokemon.contains_key(&name) {
                    Some(name.clone())
                } else {
                    d.display_name.clone()
                }
            })
            .unwrap_or_else(|| name.clone());
        let entry = PokemonEntry { key: name, display };

        let jump = browser.jump_to_entry(entry.clone());

        // simple case - just have all pokemon base forms
        let mut pokemon_names: Vec<String> = Vec::new();
        for (name, info) in &pokemon_data {
            let base_form = info.base.is_none_or(|b| b);
            if base_form {
                pokemon_names.push(name.to_string());
            }
        }

        pokemon_names = pokemon_names
            .iter()
            .map(|name| {
                // Some pokemon have different names in the class map and pokedex json,
                // depending on how they were generated
                self.config
                    .as_ref()
                    .unwrap()
                    .name_maps
                    .get(name)
                    .map(|s| s.as_str())
                    .unwrap_or(name)
                    .to_lowercase()
            })
            .collect();

        // Sort by pokemon number for better ordering
        pokemon_names.sort_by_key(|name| {
            pokemon_data
                .get(name)
                .and_then(|info| info.number.parse::<u32>().ok())
                .unwrap_or(9999)
        });

        let all_pokemon_entries: Vec<PokemonEntry> = pokemon_names
            .clone()
            .into_iter()
            .map(|name| {
                let display = pokemon_data
                    .get(&name)
                    .and_then(|d| {
                        if owned_pokemon.contains_key(&name) {
                            Some(name.clone())
                        } else {
                            d.display_name.clone()
                        }
                    })
                    .unwrap_or_else(|| name.clone());
                PokemonEntry { key: name, display }
            })
            .collect();

        let (info, task) = info::Info::new(
            Box::new(browser),
            entry,
            all_pokemon_entries,
            self.config.as_ref().unwrap().pokedex_json.clone(),
            owned_pokemon,
            self.config.as_ref().unwrap().saved_imgs_dir.clone(),
        );
        self.screen = Screen::Info(info);

        // forward image loading browser tasks to info
        Task::batch([
            jump.map(|m| Message::Info(info::Message::Browser(m))),
            task.map(Message::Info),
        ])
    }

    fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        if let Some(window) = self
            .windows
            .clone()
            .expect("Windows should exist!")
            .get(&window_id)
        {
            match window {
                WindowType::TopScreen => self.top_view(),
                WindowType::BottomScreen => self.bottom_view(),
            }
        } else {
            space().into()
        }
    }

    fn top_view(&self) -> Element<'_, Message> {
        if self.error.is_none() {
            match &self.screen {
                Screen::Home(home) => home.top_view().map(Message::Home),
                Screen::Register(register) => register.top_view().map(Message::Register),
                Screen::PokedexBrowser(browser) => {
                    browser.top_view(&self.common).map(Message::PokedexBrowser)
                }
                Screen::Filter(filter) => filter.top_view(&self.common).map(Message::Filter),
                Screen::Slider(slider) => slider.top_view(&self.common).map(Message::Slider),
                Screen::Loading => {
                    let new_window_button = button("Go home").on_press(Message::OpenHome);

                    let content = column![new_window_button]
                        .spacing(50)
                        .width(Fill)
                        .align_x(Center)
                        .width(200);

                    content.into()
                }
                Screen::Info(info) => info.top_view(&self.common).map(Message::Info),
                Screen::Gallery(gallery) => gallery.top_view(&self.common).map(Message::Gallery),
                Screen::Relations(relations) => {
                    relations.top_view(&self.common).map(Message::Relations)
                }
                Screen::Forms(forms) => forms.top_view(&self.common).map(Message::Forms),
            }
        } else {
            iced::widget::container(
                iced::widget::column![
                    iced::widget::text("Fatal Error Detected!")
                        .size(48)
                        .color(iced::Color::from_rgb(1.0, 0.0, 0.0))
                        .font(iced::Font {
                            weight: iced::font::Weight::Bold,
                            ..iced::Font::default()
                        }),
                    iced::widget::text("Program cannot proceed.")
                        .size(48)
                        .color(iced::Color::from_rgb(1.0, 0.0, 0.0))
                        .font(iced::Font {
                            weight: iced::font::Weight::Bold,
                            ..iced::Font::default()
                        }),
                    iced::widget::text(self.error.as_ref().unwrap().to_string())
                        .size(24)
                        .color(iced::Color::from_rgb(0.0, 0.0, 0.0)),
                ]
                .align_x(iced::Center)
                .spacing(16),
            )
            .width(iced::Fill)
            .height(iced::Fill)
            .align_x(iced::Center)
            .align_y(iced::Center)
            .style(|_| iced::widget::container::Style {
                background: Some(iced::Background::Color(iced::Color::WHITE)),
                ..Default::default()
            })
            .into()
        }
    }

    fn bottom_view(&self) -> Element<'_, Message> {
        if self.error.is_none() {
            match &self.screen {
                Screen::Home(home) => home.bottom_view().map(Message::Home),
                Screen::Register(register) => register.bottom_view().map(Message::Register),
                Screen::Filter(filter) => filter.bottom_view(&self.common).map(Message::Filter),
                Screen::Slider(slider) => slider.bottom_view(&self.common).map(Message::Slider),
                Screen::Info(info) => info.bottom_view(&self.common).map(Message::Info),
                Screen::Gallery(gallery) => gallery.bottom_view(&self.common).map(Message::Gallery),
                Screen::Relations(relations) => {
                    relations.bottom_view(&self.common).map(Message::Relations)
                }
                Screen::Forms(forms) => forms.bottom_view(&self.common).map(Message::Forms),
                Screen::PokedexBrowser(browser) => browser
                    .bottom_view(&self.common)
                    .map(Message::PokedexBrowser),
                Screen::Loading => space().into(),
            }
        } else {
            let archive = NamedArchive::load(include_dir!("assets"));
            let bytes = archive.get("fainted.jpg").unwrap();
            let handle = iced::widget::image::Handle::from_bytes(bytes.to_vec());
            iced::widget::container(iced::widget::image(handle).width(iced::Fill))
                .width(iced::Fill)
                .height(iced::Fill)
                .style(|_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(iced::Color::BLACK)),
                    ..Default::default()
                })
                .into()
        }
    }
}
