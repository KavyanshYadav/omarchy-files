mod search_cli;

use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process,
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

use file_engine::{Engine, EntryKind};

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let usage = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: file-engine list DIRECTORY [FILTER] | copy SOURCE DESTINATION | extract ARCHIVE DESTINATION | bench [ENTRIES] [SCRATCH_PARENT] | search MODE DIRECTORY QUERY | bench-search [ENTRIES] [SCRATCH_PARENT]",
        )
    };
    let engine = Engine::new()?;
    match args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .as_deref()
    {
        Some("list") => {
            let path = args.next().ok_or_else(usage)?;
            let query = args.next().unwrap_or_default();
            if args.next().is_some() {
                return Err(usage());
            }
            let snapshot = engine.browse(path.into())?.wait()?;
            let mut stdout = io::BufWriter::new(io::stdout().lock());
            for entry in snapshot.filter(&query) {
                stdout.write_all(if entry.kind == EntryKind::Directory {
                    b"d\t"
                } else {
                    b"-\t"
                })?;
                stdout.write_all(entry.name.as_bytes())?;
                stdout.write_all(b"\n")?;
            }
            stdout.flush()?;
        }
        Some("copy") => {
            let source = args.next().ok_or_else(usage)?;
            let destination = args.next().ok_or_else(usage)?;
            if args.next().is_some() {
                return Err(usage());
            }
            let bytes = engine
                .copy(source.into(), destination.into(), |_| {})?
                .wait()?;
            println!("Copied {bytes} bytes");
        }
        Some("extract") => {
            let source = args.next().ok_or_else(usage)?;
            let destination = args.next().ok_or_else(usage)?;
            if args.next().is_some() {
                return Err(usage());
            }
            let count = engine.extract(source.into(), destination.into())?.wait()?;
            println!("Extracted {count} files");
        }
        Some("search") => search_cli::run(&engine, args)?,
        Some(command @ ("bench" | "bench-search")) => {
            let count = match args.next() {
                Some(count) => count
                    .to_str()
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|count| *count > 0)
                    .ok_or_else(usage)?,
                None => 100_000,
            };
            let parent = args.next().map(PathBuf::from).unwrap_or_else(env::temp_dir);
            if args.next().is_some() {
                return Err(usage());
            }
            match command {
                "bench-search" => search_cli::benchmark(&engine, count, &parent)?,
                _ => benchmark(&engine, count, &parent)?,
            }
        }
        _ => return Err(usage()),
    }
    Ok(())
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let path = parent.join(format!("file-engine-{}-{nonce}", process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn benchmark(engine: &Engine, count: usize, parent: &Path) -> io::Result<()> {
    let scratch = Scratch::new(parent)?;
    for index in 0..count {
        let name = format!("entry-{:08x}", (index as u64).reverse_bits());
        let path = scratch.0.join(name);
        if index % 20 == 0 {
            fs::create_dir(path)?;
        } else {
            fs::File::create(path)?;
        }
    }
    let warm = engine.browse(scratch.0.clone())?.wait()?;
    assert_eq!(warm.entries().len(), count);

    println!("{count} entries, 40 warm runs per condition");
    println!(
        "{:<20} {:>12} {:>12} {:>12} {:>12} {:>12} {:>12}",
        "Condition",
        "Batch p50",
        "Batch p95",
        "Sorted p50",
        "Sorted p95",
        "Filter p50",
        "Filter p95"
    );
    measure(engine, &scratch.0, "Idle")?;

    let (started, ready) = mpsc::channel();
    let (release, blocked) = mpsc::channel::<()>();
    let extension = engine.run_extension(move |_| {
        started.send(()).map_err(io::Error::other)?;
        let _ = blocked.recv();
        Ok(())
    })?;
    ready.recv().map_err(io::Error::other)?;
    let result = measure(engine, &scratch.0, "Extension blocked");
    drop(release);
    extension.wait()?;
    result
}

fn measure(engine: &Engine, dir: &Path, label: &str) -> io::Result<()> {
    let mut first = Vec::new();
    let mut sorted = Vec::new();
    let mut filtered = Vec::new();
    for _ in 0..40 {
        let start = Instant::now();
        let (batch_time, batch) = mpsc::channel();
        let job = engine.browse_with_preview(dir.to_path_buf(), move |_| {
            let _ = batch_time.send(start.elapsed());
        })?;
        let snapshot = job.wait()?;
        sorted.push(start.elapsed());
        first.push(batch.recv().map_err(io::Error::other)?);
        let start = Instant::now();
        std::hint::black_box(snapshot.filter(OsStr::new("entry-a")).count());
        filtered.push(start.elapsed());
    }
    let (first_p50, first_p95) = percentiles(&mut first);
    let (sorted_p50, sorted_p95) = percentiles(&mut sorted);
    let (filter_p50, filter_p95) = percentiles(&mut filtered);
    println!(
        "{label:<20} {first_p50:>9.2} ms {first_p95:>9.2} ms {sorted_p50:>9.2} ms {sorted_p95:>9.2} ms {filter_p50:>9.2} ms {filter_p95:>9.2} ms"
    );
    Ok(())
}

fn percentiles(values: &mut [Duration]) -> (f64, f64) {
    values.sort_unstable();
    let at = |percentile: usize| {
        let index = (values.len() * percentile).div_ceil(100) - 1;
        values[index].as_secs_f64() * 1_000.0
    };
    (at(50), at(95))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn transfer_reports_cumulative_progress() -> io::Result<()> {
        use file_engine::TransferMode;
        use std::sync::{Arc, Mutex};

        let scratch = Scratch::new(&env::temp_dir())?;
        let destination = scratch.0.join("destination");
        fs::create_dir(&destination)?;
        let first = scratch.0.join("first");
        let second = scratch.0.join("second");
        fs::write(&first, vec![1; 512 * 1024])?;
        fs::write(&second, vec![2; 256 * 1024])?;
        let updates = Arc::new(Mutex::new(Vec::new()));
        let observed = updates.clone();
        let engine = Engine::new()?;
        let report = engine
            .transfer_with_progress(
                vec![first, second],
                destination,
                TransferMode::Copy,
                move |bytes, completed| observed.lock().unwrap().push((bytes, completed)),
            )?
            .wait()?;
        assert_eq!(report.copied, 2);
        let updates = updates.lock().unwrap();
        assert_eq!(updates.last(), Some(&(768 * 1024, 2)));
        assert!(
            updates
                .windows(2)
                .all(|pair| pair[0].0 <= pair[1].0 && pair[0].1 <= pair[1].1)
        );
        Ok(())
    }

    #[test]
    fn group_transfer_preserves_conflicts_and_copies_nested_directories() -> io::Result<()> {
        use file_engine::TransferMode;

        let scratch = Scratch::new(&env::temp_dir())?;
        let source = scratch.0.join("from");
        let target = scratch.0.join("to");
        fs::create_dir_all(source.join("nested").join("inner"))?;
        fs::create_dir(&target)?;
        fs::write(source.join("a"), b"A")?;
        fs::write(source.join("b"), b"B")?;
        fs::write(target.join("b"), b"existing")?;
        fs::write(source.join("nested/inner/note"), b"note")?;
        symlink("inner/note", source.join("nested/link"))?;
        let engine = Engine::new()?;

        let moved = engine
            .transfer(
                vec![source.join("a"), source.join("b")],
                target.clone(),
                TransferMode::Auto,
            )?
            .wait()?;
        assert_eq!(moved.moved, 1);
        assert_eq!(moved.outputs, vec![target.join("a")]);
        assert_eq!(moved.failures.len(), 1);
        assert_eq!(moved.failures[0].1.kind(), io::ErrorKind::AlreadyExists);
        assert!(!source.join("a").exists());
        assert_eq!(fs::read(target.join("a"))?, b"A");
        assert_eq!(fs::read(target.join("b"))?, b"existing");
        assert_eq!(fs::read(source.join("b"))?, b"B");

        let kept = engine
            .transfer(
                vec![source.join("b")],
                target.clone(),
                TransferMode::CopyKeepBoth,
            )?
            .wait()?;
        assert_eq!(kept.outputs, vec![target.join("b (1)")]);
        assert_eq!(fs::read(target.join("b (1)"))?, b"B");
        assert_eq!(fs::read(target.join("b"))?, b"existing");

        let copied = engine
            .transfer(
                vec![source.join("nested"), source.join("nested/inner/note")],
                target.clone(),
                TransferMode::Copy,
            )?
            .wait()?;
        assert_eq!(copied.copied, 1);
        assert!(copied.failures.is_empty());
        assert_eq!(fs::read(target.join("nested/inner/note"))?, b"note");
        assert_eq!(
            fs::read_link(target.join("nested/link"))?,
            std::path::Path::new("inner/note")
        );
        assert!(source.join("nested/inner/note").exists());

        let inside = engine
            .transfer(
                vec![source.join("nested")],
                source.join("nested/inner"),
                TransferMode::Copy,
            )?
            .wait()?;
        assert_eq!(inside.failures[0].1.kind(), io::ErrorKind::InvalidInput);
        assert!(!source.join("nested/inner/nested").exists());
        Ok(())
    }

    #[test]
    fn creates_zip_from_literal_selection_without_replacing_output() -> io::Result<()> {
        if std::process::Command::new("bsdtar")
            .arg("--version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let scratch = Scratch::new(&env::temp_dir())?;
        let source = scratch.0.join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("-selected.txt"), b"archive fixture")?;
        fs::write(source.join("unselected.txt"), b"leave this out")?;
        let engine = Engine::new()?;
        let archive = source.join("fixture.zip");
        let names = vec!["-selected.txt".into()];
        engine
            .create_zip(source.clone(), names.clone(), archive.clone())?
            .wait()?;
        let original = fs::read(&archive)?;
        let duplicate = engine
            .create_zip(source, names, archive.clone())?
            .wait()
            .unwrap_err();
        assert_eq!(duplicate.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&archive)?, original);

        let destination = scratch.0.join("output");
        assert_eq!(engine.extract(archive, destination.clone())?.wait()?, 1);
        assert_eq!(
            fs::read(destination.join("-selected.txt"))?,
            b"archive fixture"
        );
        assert!(!destination.join("unselected.txt").exists());
        Ok(())
    }

    #[test]
    fn extracts_only_the_named_archive_member() -> io::Result<()> {
        if std::process::Command::new("bsdtar")
            .arg("--version")
            .output()
            .is_err()
        {
            return Ok(());
        }
        let scratch = Scratch::new(&env::temp_dir())?;
        let selected = scratch.0.join("selected");
        fs::create_dir(&selected)?;
        fs::write(selected.join("note.txt"), "selected")?;
        fs::write(scratch.0.join("other.txt"), "keep outside")?;
        let engine = Engine::new()?;
        let archive = scratch.0.join("fixture.zip");
        engine
            .create_zip(
                scratch.0.clone(),
                vec!["selected".into(), "other.txt".into()],
                archive.clone(),
            )?
            .wait()?;
        let output = scratch.0.join("output");
        assert_eq!(
            engine
                .extract_member(archive.clone(), output.clone(), "selected/note.txt".into())?
                .wait()?,
            1
        );
        assert_eq!(fs::read(output.join("selected/note.txt"))?, b"selected");
        assert!(!output.join("other.txt").exists());
        assert!(
            engine
                .extract_member(archive, scratch.0.join("invalid"), "*".into())?
                .wait()
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn extracts_archive_without_replacing_destination() -> io::Result<()> {
        use std::process::Command;

        if Command::new("bsdtar").arg("--version").output().is_err() {
            return Ok(());
        }
        let scratch = Scratch::new(&env::temp_dir())?;
        let source = scratch.0.join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("note.txt"), b"archive fixture")?;
        let archive = scratch.0.join("fixture.zip");
        let status = Command::new("bsdtar")
            .arg("--format=zip")
            .arg("-cf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("note.txt")
            .status()?;
        assert!(status.success());

        let engine = Engine::new()?;
        let destination = scratch.0.join("output");
        assert_eq!(
            engine
                .extract(archive.clone(), destination.clone())?
                .wait()?,
            1
        );
        let note = destination.join("note.txt");
        assert_eq!(fs::read(&note)?, b"archive fixture");
        fs::write(&note, b"keep me")?;
        let failure = engine.extract(archive, destination)?.wait().unwrap_err();
        assert_eq!(failure.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&note)?, b"keep me");

        let corrupt = scratch.0.join("corrupt.zip");
        fs::write(&corrupt, b"not an archive")?;
        let failed = scratch.0.join("failed");
        assert!(engine.extract(corrupt, failed.clone())?.wait().is_err());
        assert!(!failed.exists());
        assert!(!fs::read_dir(&scratch.0)?.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".file-engine-extract-")
        }));
        Ok(())
    }

    #[test]
    fn browse_preserves_bytes_and_fetches_symlink_metadata() -> io::Result<()> {
        let dir = Scratch::new(&env::temp_dir())?;
        let raw = OsStr::from_bytes(b"name-\xff");
        fs::write(dir.0.join(raw), b"x")?;
        fs::create_dir(dir.0.join("folder"))?;
        symlink("missing", dir.0.join("link"))?;

        let engine = Engine::new()?;
        let snapshot = engine.browse(dir.0.clone())?.wait()?;
        assert_eq!(snapshot.entries()[0].kind, EntryKind::Directory);
        assert!(snapshot.metadata(1)?.is_symlink());
        assert_eq!(
            snapshot.filter(OsStr::new("NAME")).next().unwrap().name,
            raw
        );
        fs::remove_file(dir.0.join(raw))?;
        assert_eq!(
            snapshot.metadata(2).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        Ok(())
    }

    #[test]
    fn cancelled_copy_never_publishes_or_leaves_a_temporary_file() -> io::Result<()> {
        let dir = Scratch::new(&env::temp_dir())?;
        let source = dir.0.join("source");
        let destination = dir.0.join("target");
        fs::write(&source, vec![7; 512 * 1024])?;
        let engine = Engine::new()?;
        let (at_progress, progress) = mpsc::channel();
        let (resume, paused) = mpsc::channel::<()>();
        let mut paused = Some(paused);
        let running = engine.copy(source.clone(), destination.clone(), move |_| {
            if let Some(paused) = paused.take() {
                let _ = at_progress.send(());
                let _ = paused.recv();
            }
        })?;
        progress
            .recv_timeout(Duration::from_secs(5))
            .map_err(io::Error::other)?;
        assert!(!destination.exists());
        let snapshot = engine.browse(dir.0.clone())?.wait()?;
        assert!(snapshot.filter(OsStr::new("source")).next().is_some());

        running.cancel();
        drop(resume);
        assert_eq!(
            running.wait().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(fs::read_dir(&dir.0)?.count(), 1);

        fs::write(&destination, b"existing")?;
        let error = engine
            .copy(source.clone(), destination.clone(), |_| {})?
            .wait()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&destination)?, b"existing");
        assert_eq!(fs::read_dir(&dir.0)?.count(), 2);

        fs::remove_file(&destination)?;
        assert_eq!(
            engine
                .copy(source.clone(), destination.clone(), |_| {})?
                .wait()?,
            512 * 1024
        );
        assert_eq!(fs::read(destination)?, fs::read(source)?);
        Ok(())
    }
}
