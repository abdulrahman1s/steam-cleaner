mod acf;
mod cleaner;
mod manifest;
mod steam;

use std::collections::BTreeSet;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};
use clap::Parser;
use dialoguer::theme::ColorfulTheme;
use dialoguer::{Confirm, FuzzySelect};

use cleaner::{build_plan, execute_plan};
use manifest::{load_allow_list, normalize_manifest_path};
use steam::{discover_games, find_depot_manifests, Game};

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Steam installation root. Defaults to common Steam locations.
    #[arg(long, value_name = "DIR")]
    steam_root: Option<PathBuf>,

    /// Extra Steam library folder to scan. This is the folder that contains steamapps/.
    #[arg(long, value_name = "DIR")]
    library: Vec<PathBuf>,

    /// Clean this app id instead of opening the interactive selector.
    #[arg(long, value_name = "APPID")]
    app_id: Option<u32>,

    /// Clean this directory with explicit --manifest files instead of Steam discovery.
    #[arg(long, value_name = "DIR")]
    game_dir: Option<PathBuf>,

    /// Manifest file to use. Can be repeated. Supports local Steam depot manifests and plaintext path lists.
    #[arg(long, value_name = "FILE")]
    manifest: Vec<PathBuf>,

    /// Keep an extra relative path even if it is not in the manifest. Can be repeated.
    #[arg(long, value_name = "RELATIVE_PATH")]
    keep: Vec<String>,

    /// List discovered Steam games and exit.
    #[arg(long)]
    list: bool,

    /// Preview what would be deleted without removing anything.
    #[arg(long)]
    dry_run: bool,

    /// Delete without an interactive confirmation prompt.
    #[arg(long)]
    yes: bool,

    /// Continue even when some manifests cannot be read. This can delete legitimate Steam files.
    #[arg(long)]
    allow_partial_manifests: bool,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if cli.game_dir.is_some() {
        if cli.manifest.is_empty() {
            bail!("--game-dir requires at least one --manifest file");
        }
        return clean_explicit_directory(cli);
    }

    let games = discover_games(cli.steam_root.as_deref(), &cli.library)?;
    if games.is_empty() {
        bail!("no installed Steam games were found");
    }

    if cli.list {
        print_game_list(&games);
        return Ok(());
    }

    let game = select_game(&games, cli.app_id)?;
    let manifest_paths = if cli.manifest.is_empty() {
        find_depot_manifests(&game)
            .with_context(|| format!("failed to locate depot manifests for {}", game.name))?
    } else {
        cli.manifest.clone()
    };

    if manifest_paths.is_empty() {
        bail!(
            "no local depot manifests were found for {} ({})\nSteam appmanifest files identify depot manifest ids, but they do not contain the actual file list.\nRun Steam's verify flow once so depot manifests are cached, or pass explicit --manifest files.",
            game.name,
            game.app_id
        );
    }

    clean_game_dir(
        game.install_path.clone(),
        game.label(),
        manifest_paths,
        &cli.keep,
        cli.dry_run,
        cli.yes,
        cli.allow_partial_manifests,
    )
}

fn clean_explicit_directory(cli: Cli) -> Result<()> {
    let game_dir = cli.game_dir.context("--game-dir was not set")?;
    let label = game_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("selected directory")
        .to_owned();

    clean_game_dir(
        game_dir,
        label,
        cli.manifest,
        &cli.keep,
        cli.dry_run,
        cli.yes,
        cli.allow_partial_manifests,
    )
}

fn select_game(games: &[Game], app_id: Option<u32>) -> Result<Game> {
    if let Some(app_id) = app_id {
        return games
            .iter()
            .find(|game| game.app_id == app_id)
            .cloned()
            .with_context(|| {
                format!("app id {app_id} was not found in the discovered Steam libraries")
            });
    }

    let items: Vec<String> = games
        .iter()
        .map(|game| {
            format!(
                "{:<44} {:>9}  {}",
                truncate(&game.name, 44),
                game.app_id,
                format_bytes(game.size_on_disk.unwrap_or(0))
            )
        })
        .collect();

    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        if let Some(game) = select_game_with_fzf(games)? {
            return Ok(game);
        }
    }

    let theme = ColorfulTheme::default();
    let index = FuzzySelect::with_theme(&theme)
        .with_prompt("Game")
        .items(&items)
        .max_length(16)
        .default(0)
        .interact()
        .context("interactive game selection failed")?;

    Ok(games[index].clone())
}

fn select_game_with_fzf(games: &[Game]) -> Result<Option<Game>> {
    let mut child = match Command::new("fzf")
        .arg("--height=80%")
        .arg("--layout=reverse")
        .arg("--border")
        .arg("--prompt=Game > ")
        .arg("--header=Type to filter. Enter selects, Esc cancels.")
        .arg("--delimiter=\t")
        .arg("--with-nth=1,2,3,4")
        .arg("--nth=1,2,4")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("failed to start fzf"),
    };

    {
        let stdin = child.stdin.as_mut().context("failed to open fzf stdin")?;
        for game in games {
            writeln!(
                stdin,
                "{}\t{}\t{}\t{}",
                sanitize_cell(&game.name),
                game.app_id,
                format_bytes(game.size_on_disk.unwrap_or(0)),
                sanitize_cell(&compact_path(&game.install_path))
            )
            .context("failed to write games to fzf")?;
        }
    }

    let output = child.wait_with_output().context("failed to wait for fzf")?;
    if !output.status.success() {
        let code = output.status.code().unwrap_or_default();
        if matches!(code, 1 | 130) {
            bail!("game selection cancelled");
        }
        return Ok(None);
    }

    let selected = String::from_utf8(output.stdout).context("fzf returned non-UTF-8 output")?;
    let app_id = selected
        .split('\t')
        .nth(1)
        .context("fzf output did not contain an app id")?
        .trim()
        .parse::<u32>()
        .context("fzf output contained an invalid app id")?;

    games
        .iter()
        .find(|game| game.app_id == app_id)
        .cloned()
        .map(Some)
        .with_context(|| format!("selected app id {app_id} is no longer available"))
}

fn clean_game_dir(
    game_dir: PathBuf,
    label: String,
    manifest_paths: Vec<PathBuf>,
    keep: &[String],
    dry_run: bool,
    yes: bool,
    allow_partial_manifests: bool,
) -> Result<()> {
    if !game_dir.is_dir() {
        bail!("game directory does not exist: {}", game_dir.display());
    }

    print_section("Target");
    print_field("Game", &label);
    print_field("Folder", compact_path(&game_dir));
    print_field("Manifests", manifest_paths.len().to_string());
    for path in &manifest_paths {
        println!("  {}", compact_path(path));
    }

    let mut allow_list = load_allow_list(&manifest_paths)?;
    if !allow_list.warnings.is_empty() {
        print_section("Skipped Manifests");
        for warning in &allow_list.warnings {
            println!("  {warning}");
        }

        if !allow_partial_manifests {
            bail!(
                "refusing to clean with an incomplete manifest set\n{} of {} manifests could not be used, so the delete plan would be unsafe.\nSteam may verify a game while keeping some depot filenames encrypted.\nPass a complete plaintext manifest list, or use --allow-partial-manifests only when you know the skipped depots do not belong in the target folder.",
                allow_list.warnings.len(),
                manifest_paths.len()
            );
        }

        println!("Continuing with partial manifests because --allow-partial-manifests was set.");
    }

    for keep_path in keep {
        let normalized = normalize_manifest_path(keep_path)
            .with_context(|| format!("invalid --keep path: {keep_path}"))?;
        allow_list.files.insert(normalized, 0);
    }

    if allow_list.files.is_empty() {
        bail!("manifest allow-list is empty; refusing to clean");
    }

    let allowed: BTreeSet<String> = allow_list.files.keys().cloned().collect();
    let plan = build_plan(&game_dir, &allowed)?;

    print_section("Scan");
    print_field("Manifest files", allow_list.files.len().to_string());
    print_field("Removable files", plan.files.len().to_string());
    print_field("Empty dirs", plan.empty_dirs.len().to_string());
    print_field("Recoverable", format_bytes(plan.bytes));

    if plan.files.is_empty() && plan.empty_dirs.is_empty() {
        print_section("Result");
        println!("Nothing to delete. The folder already matches the manifest allow-list.");
        return Ok(());
    }

    print_plan(&plan, dry_run);

    if dry_run {
        print_section("Dry Run");
        print_field("Would save", format_bytes(plan.bytes));
        print_field("Files", plan.files.len().to_string());
        print_field("Directories", plan.empty_dirs.len().to_string());
        return Ok(());
    }

    if !yes {
        let theme = ColorfulTheme::default();
        let confirmed = Confirm::with_theme(&theme)
            .with_prompt(format!(
                "Delete {} files and recover {}?",
                plan.files.len(),
                format_bytes(plan.bytes)
            ))
            .default(false)
            .interact()
            .context("confirmation prompt failed")?;
        if !confirmed {
            println!("Aborted.");
            return Ok(());
        }
    }

    let report = execute_plan(&plan)?;
    print_section("Deleted");
    for deleted in &report.deleted_files {
        println!("{:>11}  {}", format_bytes(deleted.bytes), deleted.relative);
    }
    if !report.deleted_dirs.is_empty() {
        print_section("Removed Empty Directories");
    }
    for deleted in &report.deleted_dirs {
        println!("  {}/", deleted.relative);
    }
    if !report.skipped_dirs.is_empty() {
        print_section("Skipped Directories");
    }
    for skipped in &report.skipped_dirs {
        eprintln!("  {}/ (not empty)", skipped.relative);
    }

    print_section("Result");
    print_field("Saved", format_bytes(report.bytes));
    print_field("Deleted files", report.deleted_files.len().to_string());
    print_field("Removed dirs", report.deleted_dirs.len().to_string());

    Ok(())
}

fn print_plan(plan: &cleaner::CleanupPlan, dry_run: bool) {
    let title = if dry_run {
        "Dry-Run Plan"
    } else {
        "Delete Plan"
    };
    print_section(title);

    if !plan.files.is_empty() {
        println!("Files");
    }
    for file in &plan.files {
        println!("{:>11}  {}", format_bytes(file.bytes), file.relative);
    }
    if !plan.empty_dirs.is_empty() {
        println!();
        println!("Empty directories");
    }
    for dir in &plan.empty_dirs {
        println!("             {}/", dir.relative);
    }
}

fn print_game_list(games: &[Game]) {
    println!("{:<9} {:>11}  {:<44}  Folder", "App ID", "Size", "Game");
    println!("{:-<9} {:-<11}  {:-<44}  {:-<32}", "", "", "", "");
    for game in games {
        println!(
            "{:<9} {:>11}  {:<44}  {}",
            game.app_id,
            format_bytes(game.size_on_disk.unwrap_or(0)),
            truncate(&game.name, 44),
            compact_path(&game.install_path)
        );
    }
}

fn print_section(title: &str) {
    println!();
    println!("{title}");
    println!("{}", "-".repeat(title.len()));
}

fn print_field(label: &str, value: impl AsRef<str>) {
    println!("{label:<16} {}", value.as_ref());
}

fn compact_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    let Some(home) = std::env::var_os("HOME") else {
        return path.into_owned();
    };
    let home = PathBuf::from(home);
    let home = home.to_string_lossy();
    if path == home {
        "~".to_owned()
    } else if let Some(stripped) = path.strip_prefix(&format!("{home}/")) {
        format!("~/{stripped}")
    } else {
        path.into_owned()
    }
}

fn sanitize_cell(value: &str) -> String {
    value
        .chars()
        .map(|char| match char {
            '\t' | '\n' | '\r' => ' ',
            char => char,
        })
        .collect()
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let mut truncated = String::new();
    for _ in 0..max_chars {
        let Some(char) = chars.next() else {
            return value.to_owned();
        };
        truncated.push(char);
    }

    if chars.next().is_some() && max_chars > 3 {
        while truncated.chars().count() > max_chars - 3 {
            truncated.pop();
        }
        truncated.push_str("...");
    }
    truncated
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}
