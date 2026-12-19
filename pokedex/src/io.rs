use anyhow::{Result, anyhow};
use config::Config;
use fs4;
use log::{debug, trace, warn};
use tokio;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::elements::gstreamer_stream::VideoFrame;
use crate::enums::{DiskInfo, FormInfo, Gender, Mega, PokedexConfig, PokemonInfo, PokemonType};
use crate::{PokedexError, ml};

use iced::widget::image::Handle;

const LOCAL_DEX_NAME: &str = "local_pokedex.json";
const SAVED_IMGS_DIR: &str = "saved_images";
const STAGING_DIR: &str = "staging";
const MISSINGNO_IMAGE: &str = "assets/missingno.png";

/// Decode image bytes to an RGBA handle plus dimensions.
fn decode_rgba(bytes: &[u8]) -> Result<(Handle, u32, u32)> {
    let img = image::load_from_memory(bytes)?.to_rgba8();
    let (w, h) = img.dimensions();
    Ok((Handle::from_rgba(w, h, img.into_raw()), w, h))
}

fn load_missingno() -> Result<(Handle, u32, u32)> {
    decode_rgba(&fs::read(MISSINGNO_IMAGE)?)
}

/// Pick the last PNG (alphabetically) in `folder`, which is the clean default pose.
fn read_default_png(folder: &Path, pokemon_name: &str) -> Result<Vec<u8>> {
    let mut entries: Vec<_> = fs::read_dir(folder)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    entries
        .into_iter()
        .rev()
        .find_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? == "png" {
                fs::read(&path).ok()
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow!("Failed to get image for pokemon {}", pokemon_name))
}

/// Build the asset paths for the given Pokémon types.
///
/// Args:
/// - types: The Pokémon types whose image paths should be generated.
///
/// Returns: A vector of asset paths for the provided type images.
pub fn get_type_images(types: Vec<PokemonType>) -> Vec<String> {
    types
        .iter()
        .map(|t| format!("assets/types/{}.png", t.to_string().to_lowercase()))
        .collect()
}

/// Load and validate the application configuration, model settings, and local data files.
///
/// Returns: A fully initialized pokedex configuration, or an error if validation fails.
pub fn validate_config() -> Result<PokedexConfig, PokedexError> {
    let config = load_settings()?;

    let filename = config.get("pokedex_location");
    if filename.is_none() {
        let mcerr = "Could not find key pokedex_location in config. Pokedex cannot be loaded.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }

    let entries = load_dex_entries(filename.unwrap())?;
    let path = config.get("sprites_location");
    if path.is_none() {
        let mcerr = "Could not find key sprites_location in config. Assets cannot be loaded.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }

    let form_path = config.get("renders_location");
    if form_path.is_none() {
        let mcerr = "Could not find key renders_location in config. Assets cannot be loaded.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }

    let model_path = config.get("model_location");
    if model_path.is_none() {
        let mcerr =
            "Could not find key model_location in config. Classification model cannot be loaded.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }

    let binding = get_local_path()?.join(model_path.unwrap());
    let model =
        ml::init(binding.to_str().unwrap()).map_err(|e| PokedexError::ModelError(e.to_string()))?;

    let classes_path = config.get("classes_location");
    if classes_path.is_none() {
        let mcerr =
            "Could not find key classes_location in config. Pokemon classes cannot be mapped.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }
    let classes = load_classes(classes_path.unwrap())?;

    let conf = config.get("model_confidence");
    if conf.is_none() {
        let mcerr = "Could not find key model_confidence in config, model threshold unable to be determined.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }

    let confidence: f32 = match conf.unwrap().parse() {
        Ok(num) => num,
        Err(_) => {
            let mcerr =
                "Model confidence could not be parsed! Key model_confidence must be a valid float.";
            return Err(PokedexError::MalformedConfig(mcerr.to_string()));
        }
    };

    if confidence < 0.0 || confidence > 1.0 {
        let mcerr = "Invalid model confidence! Key model_confidence must be between 0.0 and 1.0, inclusive.";
        return Err(PokedexError::MalformedConfig(mcerr.to_string()));
    }

    // we can proceed without this, some pokemon just will have issues getting dex info
    // the map resolves discrepancies between image names and pokedex.json keys
    let mut name_maps: HashMap<String, String> = HashMap::new();
    let name_loc = config.get("name_maps");
    if name_loc.is_some() {
        name_maps = load_name_maps(name_loc.unwrap());
    } else {
        warn!("No name maps found, assuming perfect match between image names and pokedex keys");
    }

    let local_dex_path = config.get("local_dex_path");
    let dex_res = read_or_create_dex(local_dex_path);
    if dex_res.is_err() {
        return Err(PokedexError::MalformedPokedex(
            "Fatal error loading local pokedex".to_string(),
        ));
    }

    let saved_images_path = config.get("saved_images_path");
    let imgs_res = read_or_create_images_dir(saved_images_path);
    if imgs_res.is_err() {
        return Err(PokedexError::FatalError(
            "Fatal error creating images dir".to_string(),
        ));
    }

    Ok(PokedexConfig {
        pokedex_json: entries,
        sprites_location: path.unwrap().to_string(),
        form_location: form_path.unwrap().to_string(),
        session: model,
        classes: classes,
        confidence: confidence,
        name_maps,
        local_dex: dex_res.unwrap(),
        saved_imgs_dir: imgs_res.unwrap(),
    })
}

/// Read the YAML settings file into a string-to-string configuration map.
///
/// Returns: The parsed settings map, or an error if the file cannot be read.
pub fn load_settings() -> Result<HashMap<String, String>, PokedexError> {
    let cfg_path = get_local_path()?.join("pokedex_settings.yaml");
    Config::builder()
        .add_source(config::File::from(cfg_path))
        .build()
        .map_err(|e| match e {
            config::ConfigError::NotFound(_) => PokedexError::ConfigNotFound,
            e => PokedexError::MalformedConfig(e.to_string()),
        })?
        .try_deserialize::<HashMap<String, String>>()
        .map_err(|e| PokedexError::MalformedConfig(e.to_string()))
}

/// Load the Pokémon dex data from the specified JSON file.
///
/// Args:
/// - filename: The JSON file containing pokedex entries.
///
/// Returns: A map of normalized Pokémon names to their metadata.
pub fn load_dex_entries(filename: &str) -> Result<HashMap<String, PokemonInfo>, PokedexError> {
    let dex_path = get_local_path()?.join(filename);
    let dex = std::fs::read_to_string(dex_path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => PokedexError::PokedexNotFound(filename.to_string()),
        _ => PokedexError::MalformedPokedex(e.to_string()),
    })?;

    serde_json::from_str(&dex)
        .map_err(|e| PokedexError::MalformedPokedex(e.to_string()))
        .map(|raw_map: HashMap<String, PokemonInfo>| {
            // lowercase pokemon name for comparisons
            raw_map
                .into_iter()
                .map(|(k, v)| (k.to_lowercase(), v))
                .collect::<HashMap<String, PokemonInfo>>()
        })
}

/// Load the configured Pokémon class names from the provided JSON file.
///
/// Args:
/// - filename: The JSON file containing the class list.
///
/// Returns: A vector of available class names.
pub fn load_classes(filename: &str) -> Result<Vec<String>, PokedexError> {
    let classes_path = get_local_path()?.join(filename);
    let classes = std::fs::read_to_string(classes_path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => PokedexError::ClassesNotFound(filename.to_string()),
        _ => PokedexError::MalformedClasses(e.to_string()),
    })?;

    serde_json::from_str(&classes).map_err(|e| PokedexError::MalformedClasses(e.to_string()))
}

/// Load any configured name aliases used to resolve image names to pokedex entries.
///
/// Args:
/// - filename: The JSON file containing the name maps.
///
/// Returns: A map of image-name aliases to pokedex names.
pub fn load_name_maps(filename: &str) -> HashMap<String, String> {
    // If we couldn't get a local path, an error would have been thrown by the time this gets called
    let maps_path = get_local_path().unwrap().join(filename);
    let maps = std::fs::read_to_string(maps_path);
    if maps.is_ok() {
        debug!("Got name maps file");
        let res = serde_json::from_str(&maps.unwrap());
        if res.is_ok() {
            trace!("Successfully parsed maps json");
            return res.unwrap();
        } else {
            warn!("Failed to parse name maps json - proceeding without it.");
        }
    } else {
        warn!("Failed to find name maps json - proceeding without it.");
    }

    return HashMap::new();
}

/// Load the default PNG sprite bytes for the given Pokémon from the configured sprite folder.
///
/// Args:
/// - sprite_folder: The folder that contains the Pokémon sprite images.
/// - pokemon_name: The Pokémon whose sprite should be loaded.
///
/// Returns: The PNG bytes for the selected sprite, or an error if none can be found.
pub fn load_png(sprite_folder: String, pokemon_name: &str) -> Result<Vec<u8>, anyhow::Error> {
    get_local_path()
        .map_err(anyhow::Error::from)
        .and_then(|p| read_default_png(&p.join(sprite_folder).join(pokemon_name), pokemon_name))
        .or_else(|e| {
            warn!("Falling back to missingno for {pokemon_name}: {e}");
            fs::read(MISSINGNO_IMAGE).map_err(|e| anyhow!("Failed to read {MISSINGNO_IMAGE}: {e}"))
        })
}

/// Resolve the local application directory that contains the executable and data files.
///
/// Returns: The local application directory path, or an error if it cannot be determined.
pub fn get_local_path() -> Result<PathBuf, PokedexError> {
    // Get the path to the current executable
    let current_exe = env::current_exe();
    if current_exe.is_err() {
        return Err(PokedexError::FatalError(
            "Failed to get current exe!".into(),
        ));
    }
    let exe_path: PathBuf = current_exe.unwrap();

    // Get the directory containing the executable
    let exe_parent = exe_path.parent();
    if exe_parent.is_none() {
        return Err(PokedexError::FatalError(
            "Executable must be in a directory".into(),
        ));
    }
    let exe_dir: &Path = exe_parent.unwrap();

    Ok(exe_dir.into())
}

/// Save a captured video frame to the staging directory as a PNG for later classification.
///
/// Args:
/// - frame: The video frame to persist.
///
/// Returns: Nothing, or an image error if saving fails.
pub fn save_frame(frame: &VideoFrame) -> Result<(), image::ImageError> {
    // Save image to a temporary staging area while classification runs
    let path = get_local_path().map_err(|e| {
        image::ImageError::IoError(io::Error::new(io::ErrorKind::Other, e.to_string()))
    })?;
    let staging_area = path.join(STAGING_DIR);

    // remove dir could error if dir isn't present - ignore
    let _ = fs::remove_dir_all(&staging_area);
    fs::create_dir_all(&staging_area)?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("Time should go forward")
        .as_millis();

    let name = now.to_string() + ".png";

    let out_path = &staging_area.join(name);
    debug!("Saved frame to {:?}", out_path);
    image::save_buffer_with_format(
        out_path,
        &frame.data,
        frame.width,
        frame.height,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;

    Ok(())
}

/// Read the local dex file if it exists, or create it when missing.
///
/// Args:
/// - path: An optional override path for the local dex file.
///
/// Returns: A reference-cell wrapper around the loaded Pokémon list.
pub fn read_or_create_dex(
    path: Option<&String>,
) -> Result<RefCell<HashMap<String, HashSet<String>>>, anyhow::Error> {
    let out_path = if path.is_none() {
        debug!(
            "No local pokedex path in config, falling back to {}",
            LOCAL_DEX_NAME
        );
        &LOCAL_DEX_NAME.to_owned()
    } else {
        trace!("Loading local pokedex from {}", &path.unwrap());
        path.unwrap()
    };

    let path = get_local_path()?.join(out_path);

    // If there's nothing there, we'll create it
    let local_dex = match std::fs::read_to_string(&path) {
        Ok(success) => {
            trace!("Reading pokedex from: {:?}", &path);
            success
        }
        Err(e) => {
            debug!(
                "Unable to find local dex {:?}, writing to file {:?}",
                e.to_string(),
                &path
            );
            std::fs::write(path, "{}")?;
            "{}".to_string()
        }
    };

    let map: HashMap<String, HashSet<String>> = serde_json::from_str(&local_dex).map_err(|e| {
        warn!("Error parsing local pokedex: {}", e.to_string());
        PokedexError::MalformedPokedex(e.to_string())
    })?;

    return Ok(RefCell::new(map));
}

/// Persist the current Pokémon list to the local dex JSON file.
///
/// Args:
/// - pokemon_list: The updated list of Pokémon names to save.
///
/// Returns: Nothing, or an error if the file cannot be written.
pub async fn update_dex(
    pokemon_list: HashMap<String, HashSet<String>>,
) -> Result<(), anyhow::Error> {
    let config = load_settings()?;
    let local_dex_path = config.get("local_dex_path");

    let out_path = if local_dex_path.is_none() {
        debug!(
            "No local pokedex path in config, falling back to {}",
            LOCAL_DEX_NAME
        );
        &LOCAL_DEX_NAME.to_owned()
    } else {
        trace!("Loading local pokedex from {}", &local_dex_path.unwrap());
        local_dex_path.unwrap()
    };

    let path = get_local_path()?.join(out_path);
    let updated_json = match serde_json::to_string_pretty(&pokemon_list) {
        Ok(json) => {
            // trace!("Parsed pokedex json to {}", json);
            json
        }
        Err(e) => return Err(PokedexError::UpdateDexFailure(e.to_string()).into()),
    };

    tokio::fs::write(path, updated_json)
        .await
        .map_err(|e| e.into())
}

/// Ensure the saved-images directory exists and return its resolved path.
///
/// Args:
/// - path: An optional override path for the saved-images directory.
///
/// Returns: The resolved directory path as a string.
pub fn read_or_create_images_dir(path: Option<&String>) -> Result<String, anyhow::Error> {
    let out_path = if path.is_none() {
        debug!(
            "No saved images path in config, falling back to {}",
            SAVED_IMGS_DIR
        );
        &SAVED_IMGS_DIR.to_owned()
    } else {
        trace!("Found saved images dir: {}", &path.unwrap());
        path.unwrap()
    };

    let path = get_local_path()?.join(out_path);

    // Creates the folder and any missing parents.
    // If it already exists, it does nothing and returns Ok(()).
    fs::create_dir_all(&path)?;

    Ok(path.to_str().expect("Failed to read path").to_owned())
}

/// Move the most recently staged image into the dex folder for a Pokémon.
///
/// Args:
/// - dex_path: The base dex directory where Pokémon folders are stored.
/// - pokemon_name: The Pokémon folder that should receive the image.
///
/// Returns: the new path, or an error if the image cannot be copied.
pub async fn add_dex_img(
    dex_path: String,
    pokemon_name: String,
) -> Result<(String, PathBuf), anyhow::Error> {
    let imgs_path = get_local_path()?.join(STAGING_DIR);

    let dex_buf: PathBuf = dex_path.into();
    trace!("Looking for dex images in {:?}", imgs_path);

    let mut entries = tokio::fs::read_dir(&imgs_path).await?;
    let img_path: PathBuf;
    if let Some(entry) = entries.next_entry().await? {
        img_path = entry.path();
        trace!("Found path to be {:?}", img_path);
    } else {
        return Err(PokedexError::SaveDexImgError(
            "Staging dir is empty! No image to save.".to_string(),
        )
        .into());
    }

    let save_dir = dex_buf.join(pokemon_name.clone());
    tokio::fs::create_dir_all(&save_dir).await?;
    trace!("Saving image to {:?}", save_dir);

    let dest = save_dir.join(&img_path.file_name().unwrap());
    tokio::fs::copy(imgs_path.join(&img_path), &dest).await?;

    debug!("Moved image to {:?}", dest);
    Ok((pokemon_name, dest))
}

pub async fn delete_dex_img(dex_path: String) -> Result<String, anyhow::Error> {
    debug!("Deleting selected image {}", dex_path);
    tokio::fs::remove_file(dex_path.clone()).await?;

    Ok(dex_path)
}

#[derive(Clone, Debug, PartialEq)]
pub struct GalleryImage {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
    pub path: String,
    pub thumbnail: bool,
}

const THUMBNAIL_FILE: &str = "thumbnail.txt";

pub fn set_thumbnail(dir: &Path, image: &Path) -> Result<(), String> {
    let name = image
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name").to_string())?;
    fs::write(dir.join(THUMBNAIL_FILE), name.to_string_lossy().as_bytes())
        .map_err(|e| e.to_string())
}

/// Read all PNG images stored for a Pokémon from the dex directory.
///
/// Args:
/// - dex_path: The base dex directory that contains Pokémon folders.
/// - pokemon_name: The name of the Pokémon whose images should be read.
///
/// Returns: A vector of PNG image bytes for the requested Pokémon.
pub async fn get_dex_images(
    dex_path: PathBuf,
    pokemon_name: String,
) -> anyhow::Result<Vec<GalleryImage>> {
    let dir = dex_path.join(pokemon_name);
    let mut read_dir = tokio::fs::read_dir(&dir).await?;
    let mut paths = Vec::new();

    while let Some(entry) = read_dir.next_entry().await? {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "png") {
            paths.push(path);
        } else {
            debug!("Skipping file {:?}", &path);
        }
    }
    paths.sort(); // read_dir order is unspecified

    // sidecar file
    let thumbnail_path: Option<PathBuf> = tokio::fs::read_to_string(dir.join(THUMBNAIL_FILE))
        .await
        .ok()
        .and_then(|s| Some(dir.join(Path::new(s.trim()).file_name()?)))
        .filter(|p| paths.contains(p))
        .or_else(|| {
            let first = paths.first().cloned();
            first.as_ref().map(|f| set_thumbnail(&dir, &f));

            first
        });

    let mut handles = Vec::with_capacity(paths.len());
    for path in paths {
        let thumb = Some(&path) == thumbnail_path.as_ref();
        let gallery_img = tokio::task::spawn_blocking(move || {
            let (handle, width, height) = fs::read(&path)
                .map_err(anyhow::Error::from)
                .and_then(|b| decode_rgba(&b))
                .or_else(|e| {
                    warn!("Failed to load {path:?}: {e}, falling back to missingno");
                    load_missingno()
                })?;
            anyhow::Ok(GalleryImage {
                handle,
                width,
                height,
                path: path.to_string_lossy().into_owned(),
                thumbnail: thumb,
            })
        })
        .await??;
        handles.push(gallery_img);
    }
    Ok(handles)
}

const UNKNOWN_TYPE_IMAGE: &str = "assets/types/unknown.png";

fn load_image(path: &str) -> Option<Handle> {
    fs::read(path)
        .map_err(anyhow::Error::from)
        .and_then(|b| decode_rgba(&b))
        .or_else(|e| {
            warn!("Failed to load image at {path:?}: {e}, falling back to missingno");
            load_missingno()
        })
        .map(|(handle, ..)| handle)
        .map_err(|e| warn!("Failed to load {MISSINGNO_IMAGE}: {e}"))
        .ok()
}

pub fn resolve_type_images(types: Vec<PokemonType>) -> Vec<Handle> {
    let mut handles: Vec<Handle> = get_type_images(types)
        .iter()
        .filter_map(|path| load_image(path))
        .collect();

    if handles.is_empty() {
        handles.extend(load_image(UNKNOWN_TYPE_IMAGE));
    }

    handles
}

pub fn get_remaining_space() -> std::result::Result<DiskInfo, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin_dir = exe.parent().ok_or("Could not determine binary directory")?;
    let available_bytes = fs4::available_space(bin_dir).map_err(|e| e.to_string())?;
    let total_bytes = fs4::total_space(bin_dir).map_err(|e| e.to_string())?;

    Ok(DiskInfo {
        used_space: total_bytes.saturating_sub(available_bytes),
        total_space: total_bytes,
    })
}

fn load_render(path: &Path, pokemon_name: &str) -> Result<Handle, anyhow::Error> {
    read_default_png(path, pokemon_name)
        .and_then(|bytes| decode_rgba(&bytes))
        .or_else(|e| {
            warn!(
                "Form render falling back to missingno for {pokemon_name} and path {path:?}: {e}"
            );
            load_missingno()
        })
        .map(|(handle, ..)| handle)
}

pub fn get_form_renders(
    render_folder: String,
    pokemon_name: String,
    form_info: FormInfo,
) -> Result<Vec<Handle>, anyhow::Error> {
    let base = get_local_path()?
        .join(render_folder)
        .join(&pokemon_name)
        .join(if form_info.shiny { "shiny" } else { "base" });

    let paths: Vec<PathBuf> = if form_info.gmax {
        vec![base.join("gmax")]
    } else if form_info.mega {
        match form_info.mega_type {
            Some(mega) => match mega {
                Mega::X => vec![base.join("mega").join("x")],
                Mega::Y => vec![base.join("mega").join("y")],
                Mega::Z => vec![base.join("mega").join("z")],
                _ => vec![base.join("mega")],
            },
            None => vec![base.join("mega")],
        }
    } else {
        match form_info.gender {
            Gender::Male => vec![base.join("male")],
            Gender::Female => vec![base.join("female")],
            Gender::Dimorphic => vec![base.join("female"), base.join("male")],
            _ => vec![base],
        }
    };

    paths
        .iter()
        .map(|path| load_render(path, &pokemon_name))
        .collect()
}

pub fn get_cry_path(pokemon: &str) -> PathBuf {
    const BASE_PATH: &str = "assets/audio/cries";
    debug!("Getting cry for {pokemon}");
    PathBuf::from(BASE_PATH).join(format!("{pokemon}.ogg"))
}
