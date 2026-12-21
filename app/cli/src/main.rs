//! musiiic-cli: MUSIIIC without its window, for scripts, Raycast and agents.
//! It shares the app's song lists, settings and library folder.

mod job;

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use music_core::jobs::Task;
use music_core::library::{self, Library, List};
use music_core::settings::{BROWSERS, CODECS, QUALITIES, SPEEDS, Settings};
use music_core::{dedup, tools_installed};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    name = "musiiic-cli",
    version,
    about = "MUSIIIC sans fenêtre : liste de morceaux, téléchargement, doublons, tri Rekordbox",
    after_help = "Codes de sortie : 0 ok, 1 erreur, 2 téléchargement terminé avec des échecs"
)]
struct Cli {
    /// Sortie JSON (download, dedup, sort : un objet par ligne)
    #[arg(long, global = true)]
    json: bool,

    /// Utiliser ce dossier de bibliothèque pour cette commande seulement
    #[arg(long, global = true, value_name = "DOSSIER")]
    library: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Ajouter des morceaux à télécharger ("Artiste - Titre" ou URL); sans argument, lit l'entrée standard
    Add { songs: Vec<String> },
    /// Afficher la liste à télécharger
    List {
        /// La liste des échecs
        #[arg(long)]
        failed: bool,
    },
    /// Retirer un morceau d'une liste
    Remove {
        song: String,
        /// De la liste des échecs
        #[arg(long)]
        failed: bool,
    },
    /// Vider une liste
    Clear {
        /// La liste des échecs
        #[arg(long)]
        failed: bool,
    },
    /// Remettre les échecs dans la liste à télécharger
    Retry,
    /// Télécharger la liste
    Download,
    /// Chercher les doublons (ne change rien sans --clean)
    Dedup {
        /// Déplacer les copies dans duplicates/ (le choix automatique ; rien n'est supprimé)
        #[arg(long)]
        clean: bool,
    },
    /// Ranger le dossier principal et unsorted/ selon les playlists Rekordbox (simulation sans --apply)
    Sort {
        /// Déplacer les fichiers (Rekordbox doit être fermé)
        #[arg(long)]
        apply: bool,
    },
    /// Noter la qualité audio de chaque morceau (note et mesures écrites dans ses étiquettes)
    Grade {
        /// Analyser aussi les morceaux déjà notés
        #[arg(long)]
        force: bool,
    },
    /// Chercher sur YouTube une meilleure version de ces morceaux et la mettre à leur place
    /// (même enregistrement, calée au début du morceau ; l'ancien va dans replaced/ ;
    /// Rekordbox doit être fermé, ses morceaux gardent repères et playlists)
    Upgrade {
        #[arg(required = true, value_name = "FICHIER")]
        files: Vec<PathBuf>,
    },
    /// Bibliothèque, listes, outils installés
    Status,
    /// Afficher ou changer le dossier de la bibliothèque
    #[command(name = "library")]
    SetLibrary { path: Option<PathBuf> },
    /// Afficher ou changer les réglages de téléchargement et de doublons
    Config {
        key: Option<Key>,
        /// La nouvelle valeur (unwanted-words : séparés par des virgules ; laya : on/off ;
        /// cookies-browser : chrome, firefox, safari… ou none ; cookies-file : un chemin ou none ;
        /// speed : conservative, balanced ou aggressive)
        value: Option<String>,
    },
}

/// The settings the command line may change (the look stays in the app).
#[derive(Clone, Copy, ValueEnum)]
enum Key {
    /// Le dossier de la bibliothèque pour les morceaux en playlist et les téléchargements
    MainFolder,
    Codec,
    Quality,
    /// Vitesse : morceaux en même temps et requêtes parallèles par fichier
    Speed,
    MinDuration,
    MaxDuration,
    UnwantedWords,
    Laya,
    CookiesBrowser,
    CookiesFile,
}

const KEYS: [Key; 10] = [
    Key::MainFolder,
    Key::Codec,
    Key::Quality,
    Key::Speed,
    Key::MinDuration,
    Key::MaxDuration,
    Key::UnwantedWords,
    Key::Laya,
    Key::CookiesBrowser,
    Key::CookiesFile,
];

fn main() -> ExitCode {
    // The command line stays in French whatever the app's language: scripts
    // (raycast/) read its output, and clap's help comes from the doc comments
    music_core::set_language("fr");
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            if json {
                println!("{}", json!({"error": format!("{e:#}")}));
            } else {
                eprintln!("Erreur : {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let json = cli.json;
    let lib = Library::new(
        cli.library.unwrap_or_else(Library::last_used),
        &Settings::load().main_folder,
    );
    let print = |text: String, value: Value| {
        if json {
            println!("{value}");
        } else if !text.is_empty() {
            println!("{text}");
        }
    };

    match cli.command {
        Command::Add { songs } => {
            let text = if songs.is_empty() {
                if std::io::stdin().is_terminal() {
                    bail!(
                        "rien à ajouter : donnez des morceaux en argument ou sur l'entrée standard"
                    );
                }
                let mut text = String::new();
                std::io::stdin().read_to_string(&mut text)?;
                text
            } else {
                songs.join("\n")
            };
            let added = List::ToDownload.add_lines(&text)?;
            let total = List::ToDownload.read().len();
            print(
                format!("{added} ajouté(s), {total} dans la liste"),
                json!({"added": added, "total": total}),
            );
        }
        Command::List { failed } => {
            let items = list(failed).read();
            print(items.join("\n"), json!(items));
        }
        Command::Remove { song, failed } => {
            if !list(failed).read().contains(&song) {
                bail!("« {song} » n'est pas dans la liste");
            }
            list(failed).remove(&song)?;
            print(format!("Retiré : {song}"), json!({"removed": song}));
        }
        Command::Clear { failed } => {
            let count = list(failed).read().len();
            list(failed).clear()?;
            print(
                format!("{count} morceau(x) retiré(s)"),
                json!({"cleared": count}),
            );
        }
        Command::Retry => {
            let moved = List::Failed.read().len();
            library::retry_failed()?;
            let total = List::ToDownload.read().len();
            print(
                format!("{moved} remis dans la liste, {total} à télécharger"),
                json!({"moved": moved, "total": total}),
            );
        }
        Command::Download => {
            let outcome = job::run(Task::Download, &lib, Settings::load(), json)?;
            if outcome.failed_tracks > 0 {
                if !json {
                    println!("Les échecs sont dans la liste : musiiic-cli list --failed");
                }
                return Ok(ExitCode::from(2));
            }
        }
        Command::Dedup { clean } => {
            let settings = Settings::load();
            let outcome = job::run(Task::FindDuplicates, &lib, settings.clone(), json)?;
            let mut files: Vec<PathBuf> = outcome
                .groups
                .iter()
                .flat_map(|group| group.copies().map(|copy| copy.path.clone()))
                .collect();
            files.sort();
            files.dedup();
            if clean && !files.is_empty() {
                job::run(Task::CleanDuplicates(files), &lib, settings, json)?;
            } else if !clean && !files.is_empty() && !json {
                println!("→ musiiic-cli dedup --clean pour déplacer les copies dans duplicates/");
            }
        }
        Command::Sort { apply } => {
            let outcome = job::run(Task::Sort { apply }, &lib, Settings::load(), json)?;
            if !apply && outcome.can_apply && !json {
                println!("→ musiiic-cli sort --apply pour appliquer (fermez Rekordbox avant)");
            }
        }
        Command::Grade { force } => {
            job::run(Task::GradeLibrary { force }, &lib, Settings::load(), json)?;
        }
        Command::Upgrade { files } => {
            let files = files
                .into_iter()
                .map(|f| std::path::absolute(&f).with_context(|| f.display().to_string()))
                .collect::<anyhow::Result<Vec<_>>>()?;
            if let Some(missing) = files.iter().find(|f| !f.is_file()) {
                bail!("fichier introuvable : {}", missing.display());
            }
            job::run(Task::Upgrade(files), &lib, Settings::load(), json)?;
        }
        Command::Status => status(&lib, json),
        Command::SetLibrary { path } => {
            let lib = match path {
                Some(path) => {
                    let (lib, problems) =
                        Library::open(std::path::absolute(path)?, &lib.main_folder);
                    for problem in problems {
                        eprintln!("Attention : {problem}");
                    }
                    lib
                }
                None => lib,
            };
            print(lib.root.display().to_string(), json!({"library": lib.root}));
        }
        Command::Config { key, value } => config(key, value, json)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn list(failed: bool) -> List {
    if failed {
        List::Failed
    } else {
        List::ToDownload
    }
}

fn status(lib: &Library, json: bool) {
    let stats = lib.stats();
    let settings = Settings::load();
    let to_download = List::ToDownload.read().len();
    let failed = List::Failed.read().len();
    let tools = tools_installed();
    let laya_installed = dedup::classifier_installed();
    if json {
        let value = json!({
            "library": lib.root,
            "bytes": stats.bytes,
            "main_folder": lib.main_folder,
            "in_playlists": stats.in_playlists,
            "unsorted": stats.unsorted,
            "to_download": to_download,
            "failed": failed,
            "tools_installed": tools,
            "laya": {"enabled": settings.use_classifier, "installed": laya_installed},
        });
        println!("{value}");
        return;
    }
    let yes_no = |b: bool| if b { "oui" } else { "non (au premier usage)" };
    println!("Bibliothèque   {}", lib.root.display());
    println!(
        "               {} morceaux, {} ({} dans {}/, {} non rangés)",
        stats.in_playlists + stats.unsorted,
        format_size(stats.bytes),
        stats.in_playlists,
        lib.main_folder,
        stats.unsorted
    );
    println!("À télécharger  {to_download}");
    println!("Échecs         {failed}");
    println!("yt-dlp/ffmpeg  {}", yes_no(tools));
    let laya = match (settings.use_classifier, laya_installed) {
        (false, _) => "désactivé",
        (true, true) => "activé",
        (true, false) => "activé, modèle téléchargé au prochain dedup (≈ 840 Mo)",
    };
    println!("Laya           {laya}");
}

/// The same as the app's: 12,3 Go, 456 Mo.
fn format_size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        format!("{gb:.1} Go").replace('.', ",")
    } else {
        format!("{:.0} Mo", bytes as f64 / 1e6)
    }
}

fn config(key: Option<Key>, value: Option<String>, json: bool) -> anyhow::Result<()> {
    let mut settings = Settings::load();
    let Some(key) = key else {
        if json {
            let all: serde_json::Map<String, Value> =
                KEYS.iter().map(|&k| (name(k), get(&settings, k))).collect();
            println!("{}", Value::Object(all));
        } else {
            for k in KEYS {
                println!("{:<15}{}", name(k), show(&get(&settings, k)));
            }
        }
        return Ok(());
    };
    if let Some(value) = value {
        set(&mut settings, key, &value)?;
        settings.save()?;
    }
    let value = get(&settings, key);
    if json {
        println!("{}", json!({ name(key): value }));
    } else {
        println!("{}", show(&value));
    }
    Ok(())
}

fn name(key: Key) -> String {
    key.to_possible_value().unwrap().get_name().to_string()
}

fn get(s: &Settings, key: Key) -> Value {
    match key {
        Key::MainFolder => json!(s.main_folder),
        Key::Codec => json!(s.codec),
        Key::Quality => json!(s.quality_kbps),
        Key::Speed => json!(s.speed),
        Key::MinDuration => json!(s.min_duration_s),
        Key::MaxDuration => json!(s.max_duration_s),
        Key::UnwantedWords => json!(s.unwanted_words),
        Key::Laya => json!(s.use_classifier),
        Key::CookiesBrowser => json!(s.cookies_browser),
        Key::CookiesFile => json!(s.cookies_file),
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        other => other.to_string(),
    }
}

fn set(s: &mut Settings, key: Key, value: &str) -> anyhow::Result<()> {
    let value = value.trim();
    let seconds = || -> anyhow::Result<u32> {
        value
            .parse()
            .with_context(|| format!("« {value} » : un nombre de secondes est attendu"))
    };
    match key {
        Key::MainFolder => {
            s.main_folder = library::folder_name(value).with_context(|| {
                format!("« {value} » : un nom de dossier est attendu (ni unsorted, ni duplicates)")
            })?;
        }
        Key::Codec => {
            let codec = value.to_lowercase();
            if !CODECS.contains(&codec.as_str()) {
                bail!(
                    "codec inconnu « {value} » (au choix : {})",
                    CODECS.join(", ")
                );
            }
            s.codec = codec;
        }
        Key::Quality => {
            let kbps: u32 = value
                .trim_end_matches("kbps")
                .trim()
                .parse()
                .ok()
                .unwrap_or(0);
            if !QUALITIES.contains(&kbps) {
                let choices: Vec<String> = QUALITIES.iter().map(u32::to_string).collect();
                bail!(
                    "qualité « {value} » impossible (au choix : {} kbps)",
                    choices.join(", ")
                );
            }
            s.quality_kbps = kbps;
        }
        Key::Speed => {
            let speed = value.to_lowercase();
            if !SPEEDS.contains(&speed.as_str()) {
                bail!(
                    "vitesse inconnue « {value} » (au choix : {})",
                    SPEEDS.join(", ")
                );
            }
            s.speed = speed;
        }
        Key::MinDuration => s.min_duration_s = seconds()?,
        Key::MaxDuration => s.max_duration_s = seconds()?,
        Key::UnwantedWords => {
            s.unwanted_words = value
                .split(',')
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(String::from)
                .collect();
        }
        Key::Laya => {
            s.use_classifier = match value.to_lowercase().as_str() {
                "on" | "true" | "oui" | "1" => true,
                "off" | "false" | "non" | "0" => false,
                _ => bail!("« {value} » : on ou off"),
            };
        }
        Key::CookiesBrowser => {
            let browser = value.to_lowercase();
            s.cookies_browser = match browser.as_str() {
                "" | "none" | "off" | "aucun" => String::new(),
                b if BROWSERS.contains(&b) => browser,
                _ => bail!(
                    "navigateur inconnu « {value} » (au choix : {} ou none)",
                    BROWSERS.join(", ")
                ),
            };
        }
        Key::CookiesFile => {
            s.cookies_file = match value.to_lowercase().as_str() {
                "" | "none" | "off" | "aucun" => String::new(),
                _ => std::fs::canonicalize(value)
                    .ok()
                    .filter(|p| p.is_file())
                    .with_context(|| format!("« {value} » : fichier introuvable"))?
                    .display()
                    .to_string(),
            };
        }
    }
    if s.min_duration_s >= s.max_duration_s {
        bail!(
            "la durée minimale ({} s) doit être inférieure à la maximale ({} s)",
            s.min_duration_s,
            s.max_duration_s
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_values_are_checked() {
        let mut s = Settings::default();
        set(&mut s, Key::Codec, "FLAC").unwrap();
        set(&mut s, Key::Quality, "192kbps").unwrap();
        set(&mut s, Key::UnwantedWords, " cover, , remix ").unwrap();
        set(&mut s, Key::Laya, "on").unwrap();
        set(&mut s, Key::Speed, "Aggressive").unwrap();
        assert_eq!(s.speed, "aggressive");
        assert_eq!((s.codec.as_str(), s.quality_kbps), ("flac", 192));
        assert_eq!(s.unwanted_words, ["cover", "remix"]);
        assert!(s.use_classifier);
        set(&mut s, Key::MainFolder, " mp3/ ").unwrap();
        assert_eq!(s.main_folder, "mp3");
        assert!(set(&mut s, Key::MainFolder, "unsorted").is_err());

        assert!(set(&mut s, Key::Codec, "ogg").is_err());
        assert!(set(&mut s, Key::Quality, "200").is_err());
        assert!(set(&mut s, Key::MinDuration, "900").is_err());
        assert!(set(&mut s, Key::Laya, "maybe").is_err());
        assert!(set(&mut s, Key::Speed, "fast").is_err());

        let mut s = Settings::default();
        set(&mut s, Key::CookiesBrowser, "Firefox").unwrap();
        assert_eq!(s.cookies_browser, "firefox");
        set(&mut s, Key::CookiesBrowser, "none").unwrap();
        assert!(s.cookies_browser.is_empty());
        assert!(set(&mut s, Key::CookiesBrowser, "netscape").is_err());

        let file = std::env::temp_dir().join("musiiic-test-cookies.txt");
        std::fs::write(&file, "# Netscape HTTP Cookie File\n").unwrap();
        set(&mut s, Key::CookiesFile, file.to_str().unwrap()).unwrap();
        assert!(std::path::Path::new(&s.cookies_file).is_absolute());
        set(&mut s, Key::CookiesFile, "none").unwrap();
        assert!(s.cookies_file.is_empty());
        assert!(set(&mut s, Key::CookiesFile, "/nowhere/cookies.txt").is_err());
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn key_names_are_kebab_case() {
        let names: Vec<String> = KEYS.iter().map(|&k| name(k)).collect();
        assert_eq!(
            names,
            [
                "main-folder",
                "codec",
                "quality",
                "speed",
                "min-duration",
                "max-duration",
                "unwanted-words",
                "laya",
                "cookies-browser",
                "cookies-file"
            ]
        );
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
