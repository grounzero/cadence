// SPDX-License-Identifier: GPL-3.0-or-later

//! The run: chunk after chunk until `STOP`, paused by files, with its log and `STATUS` line.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cadence_dataset::chunk::GameRecord;

use super::chunk::write_chunk;
use super::settings::{Build, Settings, build_refusal};
use crate::transposition_table::Table;

/// What plays one game, so a test can play a cheap one or make one panic.
pub type Player<'a> = dyn Fn(u64, u32, u8, &Table) -> GameRecord + Sync + 'a;

/// Chunks written and games in them, by start kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub chunks: u32,
    pub games: [u64; 2],
}

/// Until `STOP`: a chunk is closed at its planned count or short on a control file, and the run
/// sleeps through a pause and goes on in the next chunk.
///
/// # Errors
///
/// A refused build, a directory holding a `.tmp` or this run seed's files, a file that cannot be
/// written, or a game that panicked, whose chunk is left as a `.tmp` for `repair`.
pub fn run(settings: &Settings, build: &Build, player: &Player<'_>) -> Result<Written, String> {
    if let Some(why) = build_refusal(&build.commit_full, build.modified) {
        return Err(why.to_string());
    }
    check_settings(settings)?;
    check_dir(&settings.dir, settings.run_seed)?;
    let mut status = Status::new(settings);
    status.write(&settings.dir, "running")?;
    let mut written = Written::default();
    for chunk_index in 0.. {
        if control(&settings.dir)? == Control::Stop {
            break;
        }
        if control(&settings.dir)? == Control::Pause {
            log(&settings.dir, "paused")?;
            status.write(&settings.dir, "paused")?;
            while control(&settings.dir)? == Control::Pause {
                thread::sleep(settings.poll);
            }
            if control(&settings.dir)? == Control::Stop {
                break;
            }
            log(&settings.dir, "resumed")?;
        }
        let games = write_chunk(settings, build, chunk_index, player, &mut status)?;
        written.chunks += 1;
        for (all, these) in written.games.iter_mut().zip(games) {
            *all += these;
        }
        status.write(&settings.dir, "running")?;
    }
    status.write(&settings.dir, "stopped")?;
    Ok(written)
}

fn check_settings(settings: &Settings) -> Result<(), String> {
    if settings.standard_share > 100 {
        return Err(format!(
            "--standard-share {} is not a percentage",
            settings.standard_share
        ));
    }
    if settings.chunk_games == 0 {
        return Err("--chunk-games must be at least 1".to_string());
    }
    if settings.host.is_empty() || settings.host.len() > 32 || !settings.host.is_ascii() {
        return Err(format!(
            "the host `{}` is not ASCII of 1 to 32 bytes",
            settings.host
        ));
    }
    Ok(())
}

/// No `.tmp` waits for `repair`, and no file already carries this run seed.
fn check_dir(dir: &Path, run_seed: u64) -> Result<(), String> {
    let prefix = format!("{run_seed:016x}-");
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".tmp") {
            return Err(format!(
                "{} holds {name}; run cadence datagen repair {name} first",
                dir.display()
            ));
        }
        if name.starts_with(&prefix) {
            return Err(format!(
                "run seed {run_seed:016x} already has chunks in {}; a second run with it repeats their games",
                dir.display()
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Run,
    Pause,
    Stop,
}

/// `STOP` first, then any `PAUSE*`, each writer of a pause owning its own file.
pub(super) fn control(dir: &Path) -> Result<Control, String> {
    if dir.join("STOP").exists() {
        return Ok(Control::Stop);
    }
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        if name.to_string_lossy().starts_with("PAUSE") {
            return Ok(Control::Pause);
        }
    }
    Ok(Control::Run)
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `YYYY-MM-DDThh:mm:ssZ` from Unix seconds, by the civil calendar's day count.
#[must_use]
pub fn utc(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// One timestamped line per chunk closed and per pause and resume.
pub(super) fn log(dir: &Path, line: &str) -> Result<(), String> {
    let path = dir.join("datagen.log");
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(file, "{} {line}", utc(unix_now())).map_err(|e| format!("{}: {e}", path.display()))
}

/// The `STATUS` line, rewritten whole so a reader never sees half of one.
pub(super) struct Status {
    run_seed: u64,
    start: Instant,
    last: Instant,
    every: Duration,
    pub(super) games: [u64; 2],
    pub(super) chunk: u32,
}

impl Status {
    fn new(settings: &Settings) -> Status {
        Status {
            run_seed: settings.run_seed,
            start: Instant::now(),
            last: Instant::now(),
            every: settings.status_every,
            games: [0; 2],
            chunk: 0,
        }
    }

    pub(super) fn maybe_write(&mut self, dir: &Path) -> Result<(), String> {
        if self.last.elapsed() >= self.every {
            self.write(dir, "running")?;
        }
        Ok(())
    }

    #[expect(clippy::cast_precision_loss, reason = "a game count is far below 2^52")]
    fn write(&mut self, dir: &Path, state: &str) -> Result<(), String> {
        self.last = Instant::now();
        let secs = self.start.elapsed().as_secs_f64().max(1e-9);
        let total = self.games[0] + self.games[1];
        let mut line = String::new();
        let _ = write!(
            line,
            "run-seed {:016x} chunk {} games {total} uniform {} standard {} games-per-second {:.2} {} {}",
            self.run_seed,
            self.chunk,
            self.games[0],
            self.games[1],
            total as f64 / secs,
            state,
            utc(unix_now())
        );
        let tmp = dir.join("STATUS.partial");
        fs::write(&tmp, format!("{line}\n")).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(&tmp, dir.join("STATUS")).map_err(|e| format!("{}: {e}", tmp.display()))
    }
}
