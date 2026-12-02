use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use file_engine::{Engine, SearchOptions, SearchQuery, Snapshot};

use super::{Scratch, percentiles};

#[derive(Clone, Copy)]
enum Mode {
    Folder,
    Fuzzy,
    Names,
    Text { regex: bool },
}

impl Mode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "folder" => Some(Self::Folder),
            "fuzzy" => Some(Self::Fuzzy),
            "names" => Some(Self::Names),
            "text" => Some(Self::Text { regex: false }),
            "regex" => Some(Self::Text { regex: true }),
            _ => None,
        }
    }
}

fn request(
    mode: Mode,
    root: &Path,
    snapshot: Option<&Arc<Snapshot>>,
    query: OsString,
) -> io::Result<SearchQuery> {
    let get_snapshot = || {
        snapshot
            .cloned()
            .ok_or_else(|| io::Error::other("folder snapshot unavailable"))
    };
    Ok(match mode {
        Mode::Folder => SearchQuery::Folder {
            snapshot: get_snapshot()?,
            query,
        },
        Mode::Fuzzy => SearchQuery::Fuzzy {
            snapshot: get_snapshot()?,
            query: query.into_string().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "fuzzy query must be UTF-8")
            })?,
            limit: 100,
        },
        Mode::Names => SearchQuery::Names {
            root: root.to_owned(),
            query,
            options: SearchOptions::default(),
        },
        Mode::Text { regex } => SearchQuery::Text {
            root: root.to_owned(),
            query,
            regex,
            options: SearchOptions::default(),
        },
    })
}

pub(crate) fn run(engine: &Engine, mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let usage = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Usage: file-engine search {folder|fuzzy|names|text|regex} DIRECTORY QUERY",
        )
    };
    let mode = args
        .next()
        .as_deref()
        .and_then(|s| s.to_str())
        .and_then(Mode::parse)
        .ok_or_else(usage)?;
    let root = PathBuf::from(args.next().ok_or_else(usage)?);
    let query = args.next().ok_or_else(usage)?;
    if args.next().is_some() {
        return Err(usage());
    }

    let snapshot = if matches!(mode, Mode::Folder | Mode::Fuzzy) {
        Some(Arc::new(engine.browse(root.clone())?.wait()?))
    } else {
        None
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    for hit in engine.search(request(mode, &root, snapshot.as_ref(), query)?)? {
        let hit = hit?;
        out.write_all(hit.path.as_os_str().as_bytes())?;
        if let Some(score) = hit.score {
            write!(out, "\t{score}")?;
        }
        if let Some(text) = hit.text {
            write!(out, "\t{}\t", text.line)?;
            out.write_all(&text.bytes)?;
            if text.bytes.ends_with(b"\n") {
                continue;
            }
        }
        out.write_all(b"\n")?;
    }
    out.flush()
}

pub(crate) fn benchmark(engine: &Engine, count: usize, parent: &Path) -> io::Result<()> {
    if count < 50 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bench-search needs at least 50 entries",
        ));
    }
    let scratch = Scratch::new(parent)?;
    for index in 0..count {
        let name = if index == count / 2 {
            "q3special-record.txt".into()
        } else {
            format!("record-{:08x}.txt", (index as u64).reverse_bits())
        };
        let text = if index == count / 2 {
            "q3special record\n"
        } else {
            "ordinary record\n"
        };
        fs::write(scratch.0.join(name), text)?;
    }
    let snapshot = Arc::new(engine.browse(scratch.0.clone())?.wait()?);
    println!("{count} text files in one folder; 15 warm runs per case; times in ms");
    println!(
        "{:<9} {:<9} {:>10} {:>10} {:>10} {:>10}",
        "Mode", "Query", "First p50", "First p95", "50th p50", "50th p95"
    );
    for mode in ["folder", "fuzzy", "names", "text"] {
        let parsed = Mode::parse(mode).unwrap();
        for (label, query, expected) in [
            ("rare", "q3special", 1),
            ("broad", "record", 50),
            ("short", "e", 50),
        ] {
            let mut first = Vec::new();
            let mut fifty = Vec::new();
            for run in 0..16 {
                let request = request(parsed, &scratch.0, Some(&snapshot), query.into())?;
                let start = Instant::now();
                let mut hits = engine.search(request)?;
                let mut seen = 0;
                for hit in hits.by_ref().take(50) {
                    std::hint::black_box(hit?);
                    seen += 1;
                    if run > 0 && seen == 1 {
                        first.push(start.elapsed());
                    }
                    if run > 0 && seen == 50 {
                        fifty.push(start.elapsed());
                    }
                }
                drop(hits);
                if seen != expected {
                    return Err(io::Error::other(format!(
                        "{mode}/{label}: expected {expected} hits, got {seen}"
                    )));
                }
            }
            let (first_p50, first_p95) = percentiles(&mut first);
            let (fifty_p50, fifty_p95) = if fifty.is_empty() {
                ("—".into(), "—".into())
            } else {
                let (p50, p95) = percentiles(&mut fifty);
                (format!("{p50:.2}"), format!("{p95:.2}"))
            };
            println!(
                "{mode:<9} {label:<9} {first_p50:>10.2} {first_p95:>10.2} {fifty_p50:>10} {fifty_p95:>10}"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn replacing_a_full_result_stream_unblocks_the_search_worker() -> io::Result<()> {
        let scratch = Scratch::new(&std::env::temp_dir())?;
        for index in 0..600 {
            fs::File::create(scratch.0.join(format!("document-{index:03}")))?;
        }
        fs::File::create(scratch.0.join("q3-final-report"))?;
        let engine = Engine::new()?;
        let snapshot = Arc::new(engine.browse(scratch.0.clone())?.wait()?);
        let mut old = engine.search(SearchQuery::Folder {
            snapshot: snapshot.clone(),
            query: "document".into(),
        })?;
        assert!(old.next().transpose()?.is_some());
        old.cancel();
        assert!(old.next().is_none());
        let hits = engine
            .search(SearchQuery::Fuzzy {
                snapshot,
                query: "q3fr".into(),
                limit: 1,
            })?
            .collect::<io::Result<Vec<_>>>()?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path.file_name().unwrap(), "q3-final-report");
        assert!(hits[0].score.is_some());
        Ok(())
    }

    #[test]
    fn live_search_preserves_raw_paths_and_reports_line_numbers() -> io::Result<()> {
        if ["fd", "rg"].iter().any(|program| {
            std::process::Command::new(program)
                .arg("--version")
                .output()
                .is_err()
        }) {
            return Ok(());
        }
        let scratch = Scratch::new(&std::env::temp_dir())?;
        let path = scratch
            .0
            .join(OsString::from_vec(b"report-\xff.txt".to_vec()));
        fs::write(&path, b"regular line\nQ3 [draft]\n")?;
        fs::write(scratch.0.join(".hidden-report.txt"), b"Q3 [draft]\n")?;
        let engine = Engine::new()?;

        let names = engine
            .search(SearchQuery::Names {
                root: scratch.0.clone(),
                query: "report".into(),
                options: SearchOptions::default(),
            })?
            .collect::<io::Result<Vec<_>>>()?;
        assert_eq!(names.len(), 1);
        assert_eq!(names[0].path, path);

        for (query, regex) in [("Q3 [draft]", false), ("Q[0-9]+", true)] {
            let hits = engine
                .search(SearchQuery::Text {
                    root: scratch.0.clone(),
                    query: query.into(),
                    regex,
                    options: SearchOptions::default(),
                })?
                .collect::<io::Result<Vec<_>>>()?;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].path, path);
            assert_eq!(hits[0].text.as_ref().unwrap().line, 2);
        }

        let mut no_match = engine.search(SearchQuery::Text {
            root: scratch.0.clone(),
            query: "absent".into(),
            regex: false,
            options: SearchOptions::default(),
        })?;
        assert!(no_match.next().is_none());
        Ok(())
    }
}
