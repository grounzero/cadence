// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Read;
use std::sync::Arc;

use cadence_core::MAX_MOVES;
use cadence_dataset::sha256::sha256;
use cadence_nnue::AnyNetwork;
use cadence_nnue::net::{HEADER_LEN, LoadError};

use super::memory;
use super::say::say;
use super::{MAX_MOVE_OVERHEAD_MS, MAX_THREADS, NetOptions, Session};
use crate::level;
use crate::position::shipped_net_in;
use crate::syzygy::{MAX_PROBE_LIMIT, Tables};
use crate::transposition_table::Table;
use crate::tune::{self, Param};

impl NetOptions {
    /// `bytes` holds the net the build ships, and is empty where it ships none.
    pub(super) fn shipping(bytes: &[u8]) -> NetOptions {
        let shipped = shipped_net_in(bytes)
            .transpose()
            .map(|loaded| loaded.map(|net| (net, sha256(bytes))));
        let mut options = NetOptions {
            shipped,
            ..NetOptions::default()
        };
        options.on = options.ships();
        options.restore_shipped();
        options
    }

    /// False too where the loader refused the net the build ships.
    pub(super) fn ships(&self) -> bool {
        matches!(self.shipped, Some(Ok(_)))
    }

    fn restore_shipped(&mut self) {
        (self.net, self.key) = match &self.shipped {
            Some(Ok((net, key))) => (Some(net.clone()), Some(*key)),
            _ => (None, None),
        };
    }
}

impl Session {
    /// Names and values may both contain spaces, so the words `name` and `value` are what mark them
    /// off. A path is cut from the line and not put together from its words, so that its own
    /// spacing is kept.
    pub(super) fn set_option(&mut self, line: &str) {
        let mut name = Vec::new();
        let mut value = Vec::new();
        let mut path = "";
        let mut into_value = false;
        let mut seen_name = false;
        // Where the last word ended. Each word is looked for from there, so that an earlier copy of
        // the same text is not found instead.
        let mut end = 0;
        for tok in line.split_whitespace() {
            let at = line[end..].find(tok).map_or(end, |found| end + found);
            end = at + tok.len();
            match tok {
                "name" if !seen_name => seen_name = true,
                "value" if seen_name && !into_value => {
                    into_value = true;
                    path = line[end..].trim();
                }
                _ if into_value => value.push(tok),
                _ if seen_name => name.push(tok),
                _ => {}
            }
        }
        let name = name.join(" ");
        let value = value.join(" ");
        match name.to_ascii_lowercase().as_str() {
            "uci_chess960" => {
                if let Some(on) = check(&value) {
                    self.chess960 = on;
                }
            }
            "hash" => self.set_hash(&value),
            "multipv" => self.set_multipv(&value),
            "uci_limitstrength" => self.set_limit_strength(&value),
            "uci_elo" => self.set_elo(&value),
            "ponder" => {
                if let Some(on) = check(&value) {
                    self.ponder = on;
                }
            }
            "threads" => self.set_threads(&value),
            "move overhead" => self.set_move_overhead(&value),
            "clear hash" => {
                // A GUI has a button for this. It empties what `ucinewgame` empties, but the game
                // goes on.
                self.forget();
            }
            "syzygypath" => self.set_syzygy_path(path),
            "use nnue" => {
                let before = self.evaluator();
                if let Some(on) = check(&value) {
                    self.nnue.on = on;
                }
                self.evaluator_changed(before);
            }
            "evalfile" => {
                let before = self.evaluator();
                self.set_eval_file(path);
                self.evaluator_changed(before);
            }
            "syzygyprobelimit" => self.set_probe_limit(&value),
            // A tunable, or else ignored, because a GUI sends whatever it was told to.
            _ => {
                if let Some(param) = tune::find(&name) {
                    self.set_tunable(param, &value);
                }
            }
        }
    }

    /// Clamped and not refused, for the reason [`Session::set_hash`] gives. The value is kept under
    /// a level, though a level searches on one thread.
    fn set_threads(&mut self, value: &str) {
        let Some(asked) = spin::<usize>("Threads", value) else {
            return;
        };
        self.threads = asked.clamp(1, MAX_THREADS);
    }

    /// A value that is not a number of the parameter's kind is ignored and the old one kept, so
    /// that it can neither reach the search nor end the session.
    fn set_tunable(&mut self, param: &Param, value: &str) {
        match param.parse(value) {
            Some(stored) => param.set(&mut self.tunables, stored),
            None => say(format_args!(
                "info string setoption {}: `{value}` is not a number, keeping {}",
                param.name,
                param.spell(self.tunables.get(param.tunable))
            )),
        }
    }

    /// Clamped and not refused, for the reason [`Session::set_hash`] gives. The value is kept under
    /// a level, though a level sets its own number of lines.
    fn set_multipv(&mut self, value: &str) {
        let Some(asked) = spin::<usize>("MultiPV", value) else {
            return;
        };
        self.multipv = asked.clamp(1, MAX_MOVES);
    }

    /// `MultiPV` and `Threads` keep their values while this is on, and apply again once it is off.
    fn set_limit_strength(&mut self, value: &str) {
        if let Some(on) = check(value) {
            self.limit_strength = on;
        }
    }

    /// Has no effect while `UCI_LimitStrength` is off.
    fn set_elo(&mut self, value: &str) {
        let Some(asked) = spin::<u32>("UCI_Elo", value) else {
            return;
        };
        self.elo = asked.clamp(level::MIN_ELO, level::MAX_ELO);
    }

    /// An empty value or `<empty>` turns probing off. A search already running keeps the tables it
    /// was given.
    fn set_syzygy_path(&mut self, value: &str) {
        let value = value.trim();
        self.syzygy_path = if value.eq_ignore_ascii_case("<empty>") {
            String::new()
        } else {
            value.to_string()
        };
        self.load_tables();
    }

    /// An empty value or `<empty>` goes back to the net the build ships, where it ships one. A file
    /// the loader refuses does the same, and the reason is said.
    fn set_eval_file(&mut self, value: &str) {
        let value = value.trim();
        self.nnue.file = if value.eq_ignore_ascii_case("<empty>") {
            String::new()
        } else {
            value.to_string()
        };
        self.nnue.restore_shipped();
        if self.nnue.file.is_empty() {
            return;
        }
        // Only a regular file is opened, because opening a named pipe waits until something writes
        // to it.
        let loaded = std::fs::metadata(&self.nnue.file)
            .map_err(|e| e.to_string())
            .and_then(|meta| {
                if meta.is_file() {
                    Ok(())
                } else {
                    Err("not a regular file".to_string())
                }
            })
            .and_then(|()| {
                std::fs::File::open(&self.nnue.file)
                    .and_then(|file| Ok((file.metadata()?.len(), file)))
                    .map_err(|e| e.to_string())
            })
            .and_then(|(size, file)| read_net(file, size));
        match loaded {
            Ok((net, key)) => {
                say(format_args!(
                    "info string EvalFile: {} loaded, provenance {}, trainer {}",
                    self.nnue.file,
                    net.provenance(),
                    net.trainer()
                ));
                self.nnue.net = Some(net);
                self.nnue.key = Some(key);
            }
            Err(e) => say(format_args!(
                "info string EvalFile: {}: {e}",
                self.nnue.file
            )),
        }
    }

    /// What scores a search: the digest of the net's file, or `None` for the handcrafted
    /// evaluation.
    fn evaluator(&self) -> Option<[u8; 32]> {
        self.nnue
            .key
            .filter(|_| self.nnue.on && self.nnue.net.is_some())
    }

    /// The table holds scores and evaluations that the old evaluator gave, so the new one starts
    /// from an empty table, as a new game does.
    fn evaluator_changed(&mut self, before: Option<[u8; 32]>) {
        if self.evaluator() != before {
            self.forget();
        }
    }

    pub(super) fn active_net(&self) -> Option<AnyNetwork> {
        if self.nnue.on && self.nnue.net.is_none() {
            say(format_args!(
                "info string Use NNUE is on and no net is loaded; the handcrafted evaluation scores this search"
            ));
        }
        self.nnue.net.clone().filter(|_| self.nnue.on)
    }

    /// Clamped and not refused, for the reason [`Session::set_hash`] gives. Zero turns probing off.
    fn set_probe_limit(&mut self, value: &str) {
        let Some(asked) = spin::<usize>("SyzygyProbeLimit", value) else {
            return;
        };
        self.probe_limit = asked.min(MAX_PROBE_LIMIT);
        self.load_tables();
    }

    /// Checks each file's name and size but opens none. A table is opened when a probe first needs
    /// it.
    fn load_tables(&mut self) {
        if self.syzygy_path.is_empty() {
            self.tables = None;
            return;
        }
        let (mut tables, problems) = Tables::load(&self.syzygy_path, self.probe_limit);
        tables.notify_with(|line| say(format_args!("info string {line}")));
        for problem in problems {
            say(format_args!("info string SyzygyPath: {problem}"));
        }
        say(format_args!(
            "info string SyzygyPath: {} table files, probing up to {} pieces",
            tables.files(),
            tables.cardinality()
        ));
        self.tables = (tables.cardinality() > 0).then(|| Arc::new(tables));
    }

    /// Clamped and not refused, for the reason [`Session::set_hash`] gives.
    fn set_move_overhead(&mut self, value: &str) {
        let Some(asked) = spin::<u64>("Move Overhead", value) else {
            return;
        };
        self.move_overhead = asked.min(MAX_MOVE_OVERHEAD_MS);
    }

    /// The only place that reads `elo`, so that it can have no effect while `limit_strength` is
    /// off.
    pub(super) fn level(&self) -> Option<level::Policy> {
        self.limit_strength.then(|| level::policy(self.elo))
    }

    /// A value out of range is clamped and not refused, because a GUI that sends one is not going
    /// to send another.
    fn set_hash(&mut self, value: &str) {
        let Some(asked) = spin::<usize>("Hash", value) else {
            return;
        };
        let mb = Table::clamped_mb(asked);
        // Checked before the search is stopped, so that a size refused here changes nothing.
        if let Some(free) = memory::free_mb().filter(|&free| memory::too_large(mb, free)) {
            say(format_args!(
                "info string setoption Hash: {mb} MB is more than twice the {free} MB free, \
                 keeping {} MB",
                self.tt.bytes() >> 20
            ));
            return;
        }
        // The search must be stopped before the new table is made, so that `bestmove` does not wait
        // while a large table is filled. The old table is kept until the new one exists, in case
        // there is no memory for it.
        self.stop_search();
        match Table::new(mb) {
            Some(table) => {
                self.tt = Arc::new(table);
                self.clear_learned();
            }
            None => say(format_args!(
                "info string setoption Hash: {mb} MB could not be allocated, keeping {} MB",
                self.tt.bytes() >> 20
            )),
        }
    }
}

/// The header is read and checked first, so that a file that is not a net or has the wrong size is
/// refused without the rest being read.
fn read_net(file: impl Read, size: u64) -> Result<(AnyNetwork, [u8; 32]), String> {
    let mut file = file.take(HEADER_LEN as u64);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let want = AnyNetwork::file_len(&bytes).map_err(|e| e.to_string())?;
    let got = usize::try_from(size).unwrap_or(usize::MAX);
    if got != want {
        return Err(LoadError::Length { want, got }.to_string());
    }
    let rest = want - bytes.len();
    file.set_limit(rest as u64);
    bytes.reserve_exact(rest);
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    AnyNetwork::from_bytes(&bytes)
        .map(|net| (net, sha256(&bytes)))
        .map_err(|e| e.to_string())
}

/// Says so and returns `None` where the value is not a number, so that the old value is kept.
fn spin<T: std::str::FromStr>(name: &str, value: &str) -> Option<T> {
    let parsed = value.trim().parse::<T>().ok();
    if parsed.is_none() {
        say(format_args!(
            "info string setoption {name}: `{value}` is not a number, ignoring it"
        ));
    }
    parsed
}

/// Anything but `true` or `false` changes nothing, as a GUI expects.
fn check(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("true") {
        Some(true)
    } else if value.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};
    use std::path::PathBuf;

    use cadence_dataset::sha256::sha256;
    use cadence_nnue::{Network, Provenance};

    use super::{HEADER_LEN, Session, read_net};

    /// Also returns the digest of the net it ships.
    fn shipping(provenance: Provenance) -> (Session, [u8; 32]) {
        let bytes = Network::seeded(7, provenance).to_bytes();
        (Session::shipping(&bytes), sha256(&bytes))
    }

    fn net_file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "cadence-shipped-{name}-{}.cdnn",
            std::process::id()
        ));
        std::fs::write(&path, bytes).expect("write the net file");
        path
    }

    #[test]
    fn a_shipped_net_scores_by_default() {
        let (session, key) = shipping(Provenance::SelfPlay);
        assert!(session.nnue.ships());
        assert_eq!(session.evaluator(), Some(key));
    }

    #[test]
    fn eval_file_overrides_the_shipped_net_until_it_is_emptied() {
        let (mut session, key) = shipping(Provenance::SelfPlay);
        let other = Network::seeded(8, Provenance::SelfPlay).to_bytes();
        let file = net_file("override", &other);
        session.set_option(&format!("setoption name EvalFile value {}", file.display()));
        let _ = std::fs::remove_file(&file);
        assert_eq!(session.evaluator(), Some(sha256(&other)));
        session.set_option("setoption name EvalFile value <empty>");
        assert_eq!(session.evaluator(), Some(key));
    }

    #[test]
    fn a_refused_file_leaves_the_shipped_net() {
        let (mut session, key) = shipping(Provenance::SelfPlay);
        let file = net_file("refused", b"not a net");
        session.set_option(&format!("setoption name EvalFile value {}", file.display()));
        let _ = std::fs::remove_file(&file);
        assert_eq!(session.evaluator(), Some(key));
    }

    #[test]
    fn use_nnue_switches_the_shipped_net_off_and_on() {
        let (mut session, key) = shipping(Provenance::SelfPlay);
        session.set_option("setoption name Use NNUE value false");
        assert_eq!(session.evaluator(), None);
        session.set_option("setoption name Use NNUE value true");
        assert_eq!(session.evaluator(), Some(key));
    }

    #[test]
    fn a_build_that_ships_no_net_starts_handcrafted() {
        let session = Session::shipping(&[]);
        assert!(!session.nnue.on);
        assert!(session.nnue.shipped.is_none());
        assert_eq!(session.evaluator(), None);
    }

    #[test]
    fn a_shipped_net_that_is_not_self_play_is_refused() {
        let validation = Provenance::External("lichess-big3-resolved".to_string());
        for provenance in [Provenance::Canary, validation] {
            let (session, _) = shipping(provenance);
            assert!(!session.nnue.on);
            assert!(matches!(session.nnue.shipped, Some(Err(_))));
            assert_eq!(session.evaluator(), None);
        }
    }

    /// Fails the test if it is asked for more than it holds, which shows that a refusal reads no
    /// further than the header.
    struct HeaderOnly(Cursor<Vec<u8>>);

    impl Read for HeaderOnly {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            assert!(n > 0 || buf.is_empty(), "read past the header");
            Ok(n)
        }
    }

    #[test]
    fn a_foreign_file_is_named_from_its_header() {
        let foreign = HeaderOnly(Cursor::new(vec![b'x'; HEADER_LEN]));
        let refused = read_net(foreign, 1 << 30).err();
        assert_eq!(refused.as_deref(), Some("not a Cadence net file"));
    }

    #[test]
    fn a_file_of_the_wrong_size_is_refused_before_it_is_read() {
        let bytes = Network::seeded(7, Provenance::SelfPlay).to_bytes();
        let header = HeaderOnly(Cursor::new(bytes[..HEADER_LEN].to_vec()));
        let refused = read_net(header, 1 << 40).err().unwrap_or_default();
        assert!(
            refused.starts_with("1099511627776 bytes where a net is "),
            "{refused}"
        );
        let whole = u64::try_from(bytes.len()).expect("a net's length");
        let (_, key) = read_net(Cursor::new(bytes.clone()), whole).expect("the whole net loads");
        assert_eq!(key, sha256(&bytes));
    }
}
