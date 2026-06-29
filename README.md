# steam-cleaner

`steam-cleaner` is a Rust CLI tool for cleaning Steam game folders by removing files that are not part of the game’s known manifest allow-list.

It is mainly useful when you want to return a Steam game folder to a clean, Steam-installed state without manually hunting for leftover files.

For example, it can help remove leftover mod files, loose texture packs, old script loaders, reshade files, ENB files, DLL injectors, mod manager leftovers, unpacked archives, or other files that Steam’s **Verify integrity of game files** does not remove.

`steam-cleaner` discovers installed Steam games, lets you pick one, previews what would be removed, and asks for confirmation before deleting anything.

If `fzf` is available on `PATH`, it uses it for a better game picker. Otherwise, it falls back to a built-in selector.

---

## Use Cases

`steam-cleaner` is useful when:

* You installed mods manually and want to fully remove them.
* You used a mod manager, but it left files behind.
* Steam verification repaired game files but did not remove extra files.
* A game keeps crashing because of leftover mod files.
* You want to return a game folder to a clean vanilla state before reinstalling mods.
* You want to clean old ReShade, ENB, ScriptHook, ASI loader, or DLL files.
* You want to check what files in a game folder are not part of the manifest before deleting anything.
* You are moving or backing up a game and want to remove junk files first.

A common example is a heavily modded game folder such as:

* `Red Dead Redemption 2`
* `Grand Theft Auto V`
* `Skyrim`
* `Fallout 4`
* `Cyberpunk 2077`
* `The Witcher 3`
* Any game where mods are copied directly into the install directory

Steam’s own verification process can restore missing or modified official files, but it usually does not delete extra files that do not belong there. That is the gap `steam-cleaner` is meant to handle.

---

## Safety

`steam-cleaner` is designed to fail safely.

Steam `appmanifest_*.acf` files do **not** contain the full file list for a game. They only point to depot manifest IDs.

Because of that, `steam-cleaner` refuses to delete anything unless it can build a usable file allow-list from one of these sources:

* local Steam depot manifests with plaintext filenames
* explicit plaintext manifest files passed with `--manifest`

If a depot manifest contains encrypted filenames, `steam-cleaner` prints a warning and does not use that manifest.

If no usable manifests are available, cleaning stops.

By default, if any selected manifest cannot be read, `steam-cleaner` refuses to clean. This is intentional. Steam can verify a game even when some depot filenames are encrypted, and cleaning from an incomplete manifest set could delete real game files.

Destructive runs require interactive confirmation by default.

Use:

```bash
steam-cleaner --dry-run
```

to preview what would be removed without deleting anything.

Use:

```bash
steam-cleaner --yes
```

to skip the confirmation prompt.

Only use `--yes` after you have already checked the dry-run output.

The cleaner never follows symlinks and never deletes outside the selected game directory.

---

## Install

### With Cargo

From the project directory:

```bash
cargo install --path .
```

### With Nix flakes

Run directly:

```bash
nix run github:abdulrahman1s/steam-cleaner
```

### On NixOS

```nix
{
  inputs.steam-cleaner.url = "github:abdulrahman1s/steam-cleaner";

  outputs = { nixpkgs, steam-cleaner, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        steam-cleaner.nixosModules.default
        {
          programs.steam-cleaner.enable = true;
        }
      ];
    };
  };
}
```

---

## Usage

### Pick a game interactively

```bash
steam-cleaner
```

This scans your Steam libraries, shows your installed games, lets you select one, previews removable files, and asks for confirmation before deleting.

---

### Preview only

```bash
steam-cleaner --dry-run
```

This shows what would be deleted without removing anything.

Dry runs and destructive runs show:

* target game folder
* manifest count
* removable file count
* removable empty directory count
* recoverable storage

After a destructive run, the final result also shows how much storage was actually saved.

---

### Clean a specific Steam app ID

```bash
steam-cleaner --app-id 440
```

This skips the selector and cleans the game matching the given Steam app ID.

---

### List discovered games

```bash
steam-cleaner --list
```

This lists installed games found across your Steam libraries and exits.

---

### Use a specific Steam root

```bash
steam-cleaner --steam-root ~/.local/share/Steam
```

Useful if Steam is installed somewhere non-standard.

---

### Add an extra Steam library

```bash
steam-cleaner --library /mnt/games/SteamLibrary
```

Useful when your games are stored on another drive.

---

### Clean a custom directory with explicit manifests

```bash
steam-cleaner \
  --game-dir "/mnt/games/SteamLibrary/steamapps/common/Example Game" \
  --manifest ./example-game-files.txt \
  --dry-run
```

This is useful if you already have a plaintext file list from another tool or source.

Plaintext manifest files are newline-delimited relative paths:

```text
Game.exe
bin/helper.dll
data/base.pak
```

You can also prefix paths with a size column:

```text
1024 Game.exe
2048 data/base.pak
```

---

## Examples

### Remove leftover mod files after uninstalling mods

```bash
steam-cleaner --app-id 1174180 --dry-run
```

Check the output first. If it looks correct:

```bash
steam-cleaner --app-id 1174180
```

---

### Clean a game on another drive

```bash
steam-cleaner \
  --library /mnt/games/SteamLibrary \
  --app-id 489830 \
  --dry-run
```

---

### Keep a file that is not in the manifest

Some files may be intentionally kept even if they are not part of Steam’s manifest, such as custom configs, saves stored in unusual locations, or local notes.

```bash
steam-cleaner \
  --app-id 123456 \
  --keep "local-config.ini" \
  --keep "mods/my-important-file.txt" \
  --dry-run
```

If the preview looks good, run it again without `--dry-run`.

---

### Use your own manifest

```bash
steam-cleaner \
  --game-dir "/games/My Game" \
  --manifest ./official-files.txt \
  --dry-run
```

This mode is useful for non-standard installs, testing, or cases where you want full control over the allow-list.

---

## Options

| Option                      | Description                                                                                                                   |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------------- |
| `--app-id <APPID>`          | Choose a game directly by Steam app ID without opening the selector.                                                          |
| `--dry-run`                 | Preview what would be deleted without deleting files.                                                                         |
| `--yes`                     | Skip confirmation and delete immediately.                                                                                     |
| `--allow-partial-manifests` | Continue even if some manifests cannot be read. Unsafe unless you know the skipped depots do not belong in the target folder. |
| `--manifest <FILE>`         | Add a plaintext manifest file. Can be repeated.                                                                               |
| `--game-dir <DIR>`          | Clean a directory using explicit `--manifest` files.                                                                          |
| `--keep <RELATIVE_PATH>`    | Preserve an extra path even if it is not in the manifest. Can be repeated.                                                    |
| `--steam-root <DIR>`        | Scan a specific Steam installation.                                                                                           |
| `--library <DIR>`           | Add a Steam library folder to the scan.                                                                                       |
| `--list`                    | List discovered games and exit.                                                                                               |

---

## How It Works

`steam-cleaner` works by building an allow-list of files that should exist in the selected game folder, then removing files that are not in that allow-list.

The process is:

1. Discover Steam libraries from common Steam locations and `steamapps/libraryfolders.vdf`.
2. Read installed games from `steamapps/appmanifest_*.acf`.
3. Find local depot manifests for the selected game.
4. Build an allow-list of relative paths from usable manifests.
5. Walk the game directory without following symlinks.
6. Preview files that are not in the allow-list.
7. Ask for confirmation.
8. Delete removable files.
9. Remove empty directories left behind.

`steam-cleaner` only deletes files inside the selected game directory.

---

## Important Notes

This tool is not a replacement for Steam’s **Verify integrity of game files** feature.

A good cleanup flow is:

1. Run Steam’s verification first.
2. Run `steam-cleaner --dry-run`.
3. Check the removable file list.
4. Run `steam-cleaner` only if the preview looks correct.

Be extra careful with games that store user data, configs, screenshots, shader caches, or mod manager files inside the game directory. Use `--keep` for anything you want to preserve.

---

## Why Not Just Reinstall the Game?

Reinstalling a game can work, but it is often slower and more wasteful than cleaning the existing folder.

Large Steam games can be tens or even hundreds of gigabytes. Reinstalling them means downloading the whole game again, which can take a long time, use a lot of bandwidth, and be annoying if you have a slow connection, data cap, or limited storage space.

It also does not always solve the problem. If extra files were added manually by mods, ReShade, ENB, ScriptHook, ASI loaders, DLL injectors, or other external tools, those files may still remain unless the folder is fully deleted first.

`steam-cleaner` gives you a faster way to inspect and remove files that do not belong in the Steam-installed game folder, without redownloading the entire game.


---

## License

MIT
