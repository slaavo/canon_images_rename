use crate::{Photo, native, stopped};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Local, NaiveDateTime};
use process_control::{ChildExt, Control};
use rayon::prelude::*;
use std::{
    collections::HashMap,
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};

fn valid(s: &str) -> Option<&str> {
    if s.len() != 17 || s.starts_with("0000") || s.ends_with("60") {
        return None;
    }
    let date = NaiveDateTime::parse_from_str(s, "%Y_%m_%d_%H%M%S").ok()?;
    (date.format("%Y_%m_%d_%H%M%S").to_string() == s).then_some(s)
}

fn batch(files: &[&Photo], fast: &str, verbose: bool) -> Result<HashMap<String, Option<String>>> {
    ensure!(!stopped(), "Interrupted");
    let mut args = tempfile::NamedTempFile::new()?;
    for photo in files {
        let path = photo
            .path
            .to_str()
            .context("ExifTool requires UTF-8 paths")?;
        ensure!(
            !path.contains(['\n', '\r']),
            "Unsupported newline in path: {path:?}"
        );
        writeln!(args, "{path}")?;
    }
    let output = Command::new("exiftool")
        .args([
            "-j",
            fast,
            "-charset",
            "filename=utf8",
            "-d",
            "%Y_%m_%d_%H%M%S",
            "-FileName",
            "-DateTimeOriginal",
            "-CreateDate",
            "-Error",
            "-@",
        ])
        .arg(args.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Install ExifTool to read remaining metadata")?
        .controlled_with_output()
        .time_limit(Duration::from_secs(300))
        .terminate_for_timeout()
        .wait()?
        .context("ExifTool timed out")?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if verbose {
        eprint!("{stderr}");
    }
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "ExifTool failed: {stderr}"
    );
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("Invalid ExifTool output: {stderr}"))?;
    ensure!(!rows.is_empty(), "ExifTool returned no records: {stderr}");
    let mut dates = HashMap::new();
    for row in rows {
        if row["Error"] == "Error opening file" {
            continue;
        }
        let name = row["FileName"].as_str().context("Missing FileName")?;
        let date = ["DateTimeOriginal", "CreateDate"]
            .into_iter()
            .find_map(|tag| valid(row[tag].as_str()?))
            .map(str::to_owned);
        dates.insert(name.to_owned(), date);
    }
    Ok(dates)
}

pub fn read(files: &mut [Photo], external: bool, verbose: bool) -> Result<()> {
    if !external {
        files.par_iter_mut().for_each(|p| {
            if !stopped() {
                p.date = native::read(&p.path, &p.ext)
            }
        });
    }
    let (cr3, other): (Vec<_>, Vec<_>) = files
        .iter()
        .filter(|p| p.date.is_none())
        .partition(|p| p.ext == "cr3");
    eprintln!(
        "Native dates: {}/{}",
        files.len() - cr3.len() - other.len(),
        files.len()
    );
    if cr3.is_empty() && other.is_empty() {
        return Ok(());
    }
    let workers = rayon::current_num_threads().min(8);
    let mut batches = Vec::new();
    for (group, flag) in [(&cr3, "-fast"), (&other, "-fast2")] {
        let size = group.len().div_ceil(workers).clamp(50, 2000);
        batches.extend(group.chunks(size).map(|chunk| (chunk, flag)));
    }
    let mut dates = HashMap::new();
    for wave in batches.chunks(workers) {
        for result in wave
            .par_iter()
            .map(|(chunk, flag)| batch(chunk, flag, verbose))
            .collect::<Vec<_>>()
        {
            dates.extend(result?);
        }
    }
    let mut fallback = 0;
    for p in files.iter_mut().filter(|p| p.date.is_none()) {
        match dates.remove(&p.name) {
            Some(Some(date)) => p.date = Some(date),
            Some(None) => {
                let time = p.path.metadata().and_then(|m| m.modified());
                if let Ok(t) = time {
                    p.date = Some(
                        DateTime::<Local>::from(t)
                            .format("%Y_%m_%d_%H%M%S")
                            .to_string(),
                    );
                    fallback += 1;
                }
            }
            None => {}
        }
    }
    if fallback > 0 {
        eprintln!("Using modification time for {fallback} files");
    }
    Ok(())
}
