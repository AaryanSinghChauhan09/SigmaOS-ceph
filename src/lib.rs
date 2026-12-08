#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-ceph: ceph.conf parser and cluster config manager.
//!
//! Ceph's main config file is INI-flavoured:
//!
//! ```text
//! [global]
//! fsid = 1234-...
//! mon host = 10.0.0.1,10.0.0.2
//! [mon.a]
//! mon addr = 10.0.0.1:6789/0
//! [osd.0]
//! osd journal = /var/lib/ceph/osd/ceph-0/journal
//! ```
//!
//! - Sections: `[global]`, `[mon]`, `[osd]`, `[mds]`, `[client]`,
//!   plus per-daemon `[mon.a]`, `[osd.12]`, `[mds.foo]`,
//!   `[client.admin]`.
//! - `key = value` pairs; `#`/`;` comments; whitespace tolerant.
//! - Bare `key = value` before any section belongs to `[global]`.
//! - `include <path>` directive supported (non-recursive record).
//!
//! Env: `SIGMAOS_CEPH_CONF` overrides the config path
//! (default `/etc/ceph/ceph.conf`).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A parsed ceph.conf.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CephConf {
    /// section name → ordered (key, value) pairs.
    /// "global" is always present (possibly empty).
    pub sections: BTreeMap<String, Vec<(String, String)>>,
}

/// Default config path.
pub fn default_conf_path() -> PathBuf {
    std::env::var("SIGMAOS_CEPH_CONF")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/etc/ceph/ceph.conf"))
}

/// Read + parse a ceph.conf file.
pub fn load(path: impl AsRef<Path>) -> io::Result<CephConf> {
    let text = fs::read_to_string(path)?;
    parse_conf(&text)
}

/// Parse ceph.conf text.
pub fn parse_conf(text: &str) -> io::Result<CephConf> {
    let mut conf = CephConf::default();
    conf.sections.insert("global".into(), Vec::new());
    let mut section = "global".to_string();
    for (ln, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            let end = line.find(']').ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("ceph.conf:{}: unterminated section", ln + 1),
                )
            })?;
            section = line[1..end].trim().to_string();
            if section.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("ceph.conf:{}: empty section name", ln + 1),
                ));
            }
            conf.sections.entry(section.clone()).or_default();
            continue;
        }
        // strip trailing comment (only when preceded by whitespace,
        // so values containing '#' aren't mangled)
        let mut work = line;
        if let Some(pos) = find_comment(line) {
            work = line[..pos].trim_end();
        }
        if work.is_empty() {
            continue;
        }
        // include directive: `include <path>` (no = sign)
        if let Some(rest) = work.strip_prefix("include ") {
            conf.sections
                .entry(section.clone())
                .or_default()
                .push(("__include".into(), rest.trim().to_string()));
            continue;
        }
        let Some(eq) = work.find('=') else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("ceph.conf:{}: expected 'key = value'", ln + 1),
            ));
        };
        let key = work[..eq].trim().to_string();
        let value = work[eq + 1..].trim().to_string();
        if key.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("ceph.conf:{}: empty key", ln + 1),
            ));
        }
        conf.sections
            .entry(section.clone())
            .or_default()
            .push((key, value));
    }
    Ok(conf)
}

/// Find a comment start: '#' or ';' preceded by whitespace.
fn find_comment(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    for i in 1..b.len() {
        if (b[i] == b'#' || b[i] == b';') && b[i - 1].is_ascii_whitespace() {
            return Some(i);
        }
    }
    // comment at position 0 handled by caller's starts_with checks,
    // but a '#'/' ;' as very first char after trim is a comment too
    if b.first().is_some_and(|c| *c == b'#' || *c == b';') {
        return Some(0);
    }
    None
}

impl CephConf {
    /// All section names (sorted; "global" first).
    pub fn section_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.sections.keys().cloned().collect();
        names.sort_by(|a, b| {
            if a == "global" {
                std::cmp::Ordering::Less
            } else if b == "global" {
                std::cmp::Ordering::Greater
            } else {
                a.cmp(b)
            }
        });
        names
    }

    /// Get a key from a section (last wins — ceph allows repeats).
    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections
            .get(section)?
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Get a key from `[global]`.
    pub fn global(&self, key: &str) -> Option<&str> {
        self.get("global", key)
    }

    /// List all values for a key in a section (repeat-aware).
    pub fn get_all(&self, section: &str, key: &str) -> Vec<&str> {
        self.sections
            .get(section)
            .map(|pairs| {
                pairs
                    .iter()
                    .filter(|(k, _)| k == key)
                    .map(|(_, v)| v.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Set (replace or append) a key in a section.
    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let pairs = self.sections.entry(section.to_string()).or_default();
        if let Some(slot) = pairs.iter_mut().rev().find(|(k, _)| k == key) {
            slot.1 = value.to_string();
        } else {
            pairs.push((key.to_string(), value.to_string()));
        }
    }

    /// Remove a key from a section (all occurrences).
    pub fn unset(&mut self, section: &str, key: &str) -> bool {
        let Some(pairs) = self.sections.get_mut(section) else {
            return false;
        };
        let before = pairs.len();
        pairs.retain(|(k, _)| k != key);
        pairs.len() != before
    }

    /// Remove a whole section.
    pub fn remove_section(&mut self, section: &str) -> bool {
        self.sections.remove(section).is_some()
    }

    /// Daemon-type sections present: mon/osd/mds/client (non-global,
    /// non-per-daemon like `mon` alone).
    pub fn daemon_types(&self) -> Vec<String> {
        let mut types: Vec<String> = self
            .section_names()
            .into_iter()
            .filter(|s| s != "global")
            .filter_map(|s| s.split('.').next().map(str::to_string))
            .collect();
        types.sort();
        types.dedup();
        types
    }

    /// Per-daemon sections of a type: `[osd.0]` → "0".
    pub fn daemons(&self, dtype: &str) -> Vec<String> {
        let prefix = format!("{dtype}.");
        let mut names: Vec<String> = self
            .section_names()
            .into_iter()
            .filter_map(|s| s.strip_prefix(&prefix).map(str::to_string))
            .collect();
        names.sort();
        names
    }

    /// Render back to ceph.conf text (sections in sorted order,
    /// global first, one `key = value` per line).
    pub fn render(&self) -> String {
        let mut out = String::new();
        for name in self.section_names() {
            out.push_str(&format!("[{name}]\n"));
            if let Some(pairs) = self.sections.get(&name) {
                for (k, v) in pairs {
                    out.push_str(&format!("{k} = {v}\n"));
                }
            }
            out.push('\n');
        }
        out
    }

    /// Write atomically (tmp + rename) with .bak backup.
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        if path.exists() {
            let bak = path.with_extension("conf.bak");
            let _ = fs::copy(path, bak);
        }
        let tmp = path.with_extension("conf.tmp");
        fs::write(&tmp, self.render())?;
        fs::rename(&tmp, path)
    }

    /// Basic sanity checks.
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.global("fsid").is_none() {
            problems.push("global.fsid not set".into());
        }
        if self.global("mon host").is_none() && self.global("mon_host").is_none() {
            problems.push("global 'mon host' not set".into());
        }
        // per-daemon sections should have plausible names
        for name in self.section_names() {
            if name == "global" {
                continue;
            }
            if let Some((dtype, id)) = name.split_once('.') {
                if !matches!(dtype, "mon" | "osd" | "mds" | "client" | "mgr") {
                    problems.push(format!("unknown section type '{dtype}' in [{name}]"));
                }
                if id.is_empty() {
                    problems.push(format!("empty daemon id in [{name}]"));
                }
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_basic() {
        let text = "[global]\nfsid = abc-123\nmon host = 10.0.0.1, 10.0.0.2\n\n[mon.a]\nmon addr = 10.0.0.1:6789/0\n[osd.0]\nosd journal = /j\n";
        let c = parse_conf(text).unwrap();
        assert_eq!(c.global("fsid"), Some("abc-123"));
        assert_eq!(c.get("mon.a", "mon addr"), Some("10.0.0.1:6789/0"));
        assert_eq!(c.get("osd.0", "osd journal"), Some("/j"));
        assert_eq!(c.daemons("osd"), vec!["0"]);
        assert_eq!(c.daemons("mon"), vec!["a"]);
    }

    #[test]
    fn comments_and_whitespace() {
        let text = "# comment\n[global] ; trailing\n  key = value # tail\nkey2 = a;b\n";
        let c = parse_conf(text).unwrap();
        assert_eq!(c.global("key"), Some("value"));
        assert_eq!(c.global("key2"), Some("a;b")); // ';' not after ws? it is 'a;b' no space
    }

    #[test]
    fn bare_keys_go_to_global() {
        let text = "fsid = x\n[osd]\nhost = h\n";
        let c = parse_conf(text).unwrap();
        assert_eq!(c.global("fsid"), Some("x"));
        assert_eq!(c.get("osd", "host"), Some("h"));
    }

    #[test]
    fn set_unset_roundtrip() {
        let mut c = parse_conf("[global]\nfsid = a\n").unwrap();
        c.set("osd.3", "osd memory target", "4G");
        assert_eq!(c.get("osd.3", "osd memory target"), Some("4G"));
        c.set("osd.3", "osd memory target", "8G");
        assert_eq!(c.get("osd.3", "osd memory target"), Some("8G"));
        assert!(c.unset("osd.3", "osd memory target"));
        assert_eq!(c.get("osd.3", "osd memory target"), None);
        let rendered = c.render();
        assert!(rendered.contains("[osd.3]"));
        let c2 = parse_conf(&rendered).unwrap();
        assert_eq!(c, c2);
    }

    #[test]
    fn validate_problems() {
        let c = parse_conf("[global]\nfoo = bar\n[bogus.x]\na = b\n").unwrap();
        let p = c.validate();
        assert!(p.iter().any(|s| s.contains("fsid")));
        assert!(p.iter().any(|s| s.contains("mon host")));
        assert!(p.iter().any(|s| s.contains("unknown section")));
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("ceph-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("ceph.conf");
        let mut c = parse_conf("[global]\nfsid = z\nmon host = h\n").unwrap();
        c.set("mon.b", "mon addr", "1.2.3.4:6789/0");
        c.save(&path).unwrap();
        let c2 = load(&path).unwrap();
        assert_eq!(c, c2);
        // second save creates .bak of the first
        c.save(&path).unwrap();
        assert!(dir.join("ceph.conf.bak").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
