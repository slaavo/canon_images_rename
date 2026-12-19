mod metadata;
mod moves;
mod native;

use anyhow::{Context, Result, ensure};
use clap::Parser;
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicBool, Ordering},
};

static STOP: AtomicBool = AtomicBool::new(false);
fn stopped() -> bool {
    STOP.load(Ordering::Relaxed)
}

#[derive(Parser)]
#[command(version, about = "Organize camera photos by capture date")]
struct Options {
    #[arg(default_value = ".")]
    input: PathBuf,
    /// Destination root (defaults to input)
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Place RAW files in !orig too
    #[arg(short, long)]
    raw_subfolder: bool,
    /// Copy photos and keep the original files in place
    #[arg(short, long)]
    copy: bool,
    /// Print the plan without changing photos or output directories
    #[arg(short, long)]
    dry_run: bool,
    /// Show ExifTool diagnostics and individual transfers
    #[arg(short, long)]
    verbose: bool,
    /// Parallel workers for metadata and transfers
    #[arg(short,long,default_value_t=12,value_parser=clap::value_parser!(u8).range(1..=64))]
    workers: u8,
    /// Use ExifTool for every photo, bypassing native metadata readers
    #[arg(long)]
    exiftool_only: bool,
}

struct Photo {
    path: PathBuf,
    name: String,
    ext: String,
    date: Option<String>,
}
impl Photo {
    fn jpeg(&self) -> bool {
        matches!(self.ext.as_str(), "jpg" | "jpeg")
    }
}

fn scan(input: &Path) -> Result<Vec<Photo>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(input)? {
        if stopped() {
            break;
        }
        let entry = entry?;
        let path = entry.path();
        let Some(ext) = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        if !matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "cr3" | "nef" | "arw" | "dng" | "orf" | "raf" | "rw2"
        ) || !entry.file_type()?.is_file()
        {
            continue;
        }
        let name = path
            .file_name()
            .unwrap()
            .to_str()
            .context("Non-UTF-8 photo name")?
            .to_owned();
        files.push(Photo {
            path,
            name,
            ext,
            date: None,
        });
    }
    files.sort_by_cached_key(|p| p.name.to_lowercase());
    Ok(files)
}

// Resolve existing symlinks before processing .. even for a missing leaf.
fn resolve(path: &Path) -> Result<PathBuf> {
    let mut result = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        match part {
            Component::ParentDir => {
                result.pop();
            }
            Component::Normal(name) => {
                result.push(name);
                match result.symlink_metadata() {
                    Ok(_) => result = dunce::canonicalize(&result)?,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            _ => result.push(part),
        }
    }
    Ok(result)
}

fn existing(folder: &Path) -> io::Result<HashSet<String>> {
    match fs::read_dir(folder) {
        Ok(entries) => entries
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(e) => Err(e),
    }
}

fn reserve(names: &mut HashSet<String>, base: String) -> (String, bool) {
    if names.insert(base.clone()) {
        return (base, false);
    }
    let (stem, ext) = base.rsplit_once('.').unwrap();
    let mut i = 2;
    loop {
        let name = format!("{stem}_{i}.{ext}");
        if names.insert(name.clone()) {
            return (name, true);
        }
        i += 1;
    }
}

fn run(opt: Options) -> Result<usize> {
    let input = dunce::canonicalize(&opt.input).context("Invalid input folder")?;
    let output = match &opt.output {
        Some(p) => resolve(p)?,
        None => input.clone(),
    };
    ensure!(
        input == output || !output.starts_with(&input),
        "Output cannot be inside input"
    );
    rayon::ThreadPoolBuilder::new()
        .num_threads(opt.workers.into())
        .build_global()?;
    if opt.copy {
        eprintln!("Copy mode: source files will be retained");
    }
    let mut files = scan(&input)?;
    metadata::read(&mut files, opt.exiftool_only, opt.verbose)?;
    let mut folders = HashSet::new();
    let mut names = HashMap::new();
    let mut tasks = Vec::new();
    let mut errors = 0;
    let mut preview = io::BufWriter::new(io::stdout().lock());
    for p in files {
        if stopped() {
            return Ok(errors);
        }
        let Some(date) = &p.date else {
            eprintln!("Could not read metadata: {}", p.name);
            errors += 1;
            continue;
        };
        let day = output.join(&date[..10]);
        let folder = if p.jpeg() || opt.raw_subfolder {
            day.join("!orig")
        } else {
            day.clone()
        };
        folders.insert(day);
        let used = match names.entry(folder.clone()) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => e.insert(existing(&folder)?),
        };
        let safe = p
            .name
            .replace(|c: char| c < ' ' || r#"<>:"/\|?*"#.contains(c), "_");
        let (name, duplicate) = reserve(used, format!("{date}_{safe}"));
        let dest = folder.join(name);
        if opt.dry_run {
            let suffix = if duplicate {
                " (renamed: duplicate)"
            } else {
                ""
            };
            writeln!(preview, "  {} -> {}{suffix}", p.name, dest.display())?;
        }
        tasks.push((p.path, dest));
    }
    preview.flush()?;
    if opt.dry_run {
        eprintln!("Planned: {}, Errors: {errors}", tasks.len());
        return Ok(errors);
    }
    for day in folders {
        if stopped() {
            return Ok(errors);
        }
        fs::create_dir_all(day.join("!orig"))?;
        fs::create_dir_all(day.join("!jpg"))?;
    }
    let completed: usize = tasks
        .par_iter()
        .filter(|(src, dst)| {
            if stopped() {
                return false;
            }
            let result = if opt.copy {
                moves::copy_file(src, dst).map(drop)
            } else {
                moves::move_file(src, dst)
            };
            match result {
                Ok(()) => {
                    if opt.verbose {
                        eprintln!("{} -> {}", src.display(), dst.display());
                    }
                    true
                }
                Err(e) => {
                    eprintln!("{} -> {}: {e}", src.display(), dst.display());
                    false
                }
            }
        })
        .count();
    errors += tasks.len() - completed;
    let action = if opt.copy { "Copied" } else { "Moved" };
    eprintln!("{action}: {completed}, failed or skipped: {errors}");
    Ok(errors)
}

fn main() -> ExitCode {
    let opt = Options::parse();
    let result = ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))
        .map_err(anyhow::Error::from)
        .and_then(|_| run(opt));
    if stopped() {
        return ExitCode::from(130);
    }
    match result {
        Ok(0) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
