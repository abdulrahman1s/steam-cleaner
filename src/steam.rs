use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::acf::{self, Value};

#[derive(Debug, Clone)]
pub struct Depot {
    pub depot_id: u32,
    pub manifest_id: u64,
}

#[derive(Debug, Clone)]
pub struct Game {
    pub app_id: u32,
    pub name: String,
    pub install_path: PathBuf,
    pub library_path: PathBuf,
    pub size_on_disk: Option<u64>,
    pub depot_cache_dirs: Vec<PathBuf>,
    pub depots: Vec<Depot>,
}

impl Game {
    pub fn label(&self) -> String {
        format!("{} ({})", self.name, self.app_id)
    }
}

pub fn discover_games(steam_root: Option<&Path>, extra_libraries: &[PathBuf]) -> Result<Vec<Game>> {
    let libraries = discover_libraries(steam_root, extra_libraries)?;
    let depot_cache_dirs = depot_cache_dirs(&libraries);
    let mut games = Vec::new();

    for library in libraries {
        let steamapps = library.join("steamapps");
        let entries = match fs::read_dir(&steamapps) {
            Ok(entries) => entries,
            Err(_) => continue,
        };

        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };

            if !file_name.starts_with("appmanifest_") || !file_name.ends_with(".acf") {
                continue;
            }

            match parse_appmanifest(&path, &library, &depot_cache_dirs) {
                Ok(game) => games.push(game),
                Err(error) => eprintln!("warning: skipped {}: {error:#}", path.display()),
            }
        }
    }

    games.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then(left.app_id.cmp(&right.app_id))
    });
    games.dedup_by_key(|game| game.app_id);

    Ok(games)
}

pub fn find_depot_manifests(game: &Game) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();

    let mut candidate_dirs = game.depot_cache_dirs.clone();
    let app_content_dir = game
        .library_path
        .join("steamapps")
        .join("content")
        .join(format!("app_{}", game.app_id));
    candidate_dirs.push(app_content_dir.clone());

    for depot in &game.depots {
        let names = [
            format!("{}_{}.manifest", depot.depot_id, depot.manifest_id),
            format!("depot_{}_{}.manifest", depot.depot_id, depot.manifest_id),
            format!("manifest_{}.manifest", depot.manifest_id),
            format!("depot_{}.manifest", depot.depot_id),
        ];
        let mut dirs = candidate_dirs.clone();
        dirs.push(app_content_dir.join(format!("depot_{}", depot.depot_id)));

        for dir in &dirs {
            for name in &names {
                let path = dir.join(name);
                if path.is_file() {
                    let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if seen.insert(key) {
                        found.push(path);
                    }
                }
            }
        }
    }

    Ok(found)
}

fn depot_cache_dirs(libraries: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut seen = BTreeSet::new();

    for library in libraries {
        for dir in [
            library.join("depotcache"),
            library.join("steamapps").join("depotcache"),
        ] {
            if dir.is_dir() {
                let key = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
                if seen.insert(key) {
                    dirs.push(dir);
                }
            }
        }
    }

    dirs
}

fn discover_libraries(
    steam_root: Option<&Path>,
    extra_libraries: &[PathBuf],
) -> Result<Vec<PathBuf>> {
    let mut libraries = Vec::new();
    let mut seen = BTreeSet::new();

    let roots = if let Some(root) = steam_root {
        vec![root.to_path_buf()]
    } else {
        default_steam_roots()
    };

    for root in roots {
        add_library(&mut libraries, &mut seen, normalize_library_root(root));
    }

    for library in extra_libraries {
        add_library(
            &mut libraries,
            &mut seen,
            normalize_library_root(library.clone()),
        );
    }

    let known_libraries = libraries.clone();
    for library in known_libraries {
        let libraryfolders = library.join("steamapps").join("libraryfolders.vdf");
        if !libraryfolders.is_file() {
            continue;
        }

        for discovered in parse_libraryfolders(&libraryfolders)? {
            add_library(
                &mut libraries,
                &mut seen,
                normalize_library_root(discovered),
            );
        }
    }

    Ok(libraries)
}

fn add_library(libraries: &mut Vec<PathBuf>, seen: &mut BTreeSet<PathBuf>, library: PathBuf) {
    if library.join("steamapps").is_dir() && seen.insert(library.clone()) {
        libraries.push(library);
    }
}

fn normalize_library_root(path: PathBuf) -> PathBuf {
    if path.file_name().and_then(|name| name.to_str()) == Some("steamapps") {
        path.parent().unwrap_or(&path).to_path_buf()
    } else {
        path
    }
}

fn default_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    if let Ok(path) = env::var("STEAM_DIR") {
        roots.push(PathBuf::from(path));
    }

    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
        roots.push(home.join("Library/Application Support/Steam"));
    }

    if let Ok(path) = env::var("PROGRAMFILES(X86)") {
        roots.push(PathBuf::from(path).join("Steam"));
    }
    if let Ok(path) = env::var("PROGRAMFILES") {
        roots.push(PathBuf::from(path).join("Steam"));
    }

    roots
}

fn parse_libraryfolders(path: &Path) -> Result<Vec<PathBuf>> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read library folders from {}", path.display()))?;
    let root = acf::parse(&text)?;
    let Some(libraryfolders) = root.get("libraryfolders").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };

    let mut libraries = Vec::new();
    for value in libraryfolders.values() {
        if let Some(path) = value.as_str() {
            libraries.push(PathBuf::from(path));
            continue;
        }

        if let Some(path) = value
            .get("path")
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
        {
            libraries.push(PathBuf::from(path));
        }
    }

    Ok(libraries)
}

fn parse_appmanifest(path: &Path, library: &Path, depot_cache_dirs: &[PathBuf]) -> Result<Game> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("failed to read appmanifest {}", path.display()))?;
    let root = acf::parse(&text)?;
    let app_state = root
        .get("AppState")
        .and_then(Value::as_object)
        .context("missing AppState object")?;

    let app_id = app_state
        .get("appid")
        .and_then(Value::as_str)
        .context("missing appid")?
        .parse::<u32>()
        .context("invalid appid")?;
    let name = app_state
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Unknown game")
        .to_owned();
    let install_dir = app_state
        .get("installdir")
        .and_then(Value::as_str)
        .context("missing installdir")?;
    let install_path = library.join("steamapps").join("common").join(install_dir);
    let size_on_disk = app_state
        .get("SizeOnDisk")
        .and_then(Value::as_str)
        .and_then(|size| size.parse::<u64>().ok());

    let mut depots = Vec::new();
    if let Some(installed_depots) = app_state.get("InstalledDepots").and_then(Value::as_object) {
        for (depot_id, value) in installed_depots {
            let Ok(depot_id) = depot_id.parse::<u32>() else {
                continue;
            };
            let Some(manifest_id) = value
                .get("manifest")
                .and_then(Value::as_str)
                .and_then(|manifest| manifest.parse::<u64>().ok())
                .filter(|manifest_id| *manifest_id != 0)
            else {
                continue;
            };

            depots.push(Depot {
                depot_id,
                manifest_id,
            });
        }
    }

    Ok(Game {
        app_id,
        name,
        install_path,
        library_path: library.to_path_buf(),
        size_on_disk,
        depot_cache_dirs: depot_cache_dirs.to_vec(),
        depots,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::discover_games;

    #[test]
    fn discovers_game_from_appmanifest() {
        let temp = tempdir().unwrap();
        let steamapps = temp.path().join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        fs::write(
            steamapps.join("appmanifest_440.acf"),
            r#"
            "AppState"
            {
                "appid" "440"
                "name" "Team Fortress 2"
                "installdir" "Team Fortress 2"
                "InstalledDepots"
                {
                    "440" { "manifest" "1118032470228587934" }
                }
            }
            "#,
        )
        .unwrap();

        let games = discover_games(Some(temp.path()), &[]).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].app_id, 440);
        assert_eq!(games[0].depots[0].depot_id, 440);
    }
}
