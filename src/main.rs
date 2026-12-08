#![forbid(unsafe_code)]
//! SigmaOS-ceph — ceph.conf manager CLI.
//!
//! Commands:
//!   show [--conf PATH]                  render parsed config
//!   sections [--conf PATH]              list sections
//!   get <section> <key> [--conf PATH]   get value (last wins)
//!   get-all <section> <key>             all values for repeated key
//!   set <section> <key> <value> [--conf PATH]   set + save
//!   unset <section> <key> [--conf PATH] remove key
//!   add-section <name>                  create empty section
//!   del-section <name> [--conf PATH]    remove section
//!   daemons [type]                      per-daemon section ids
//!   validate [--conf PATH]              sanity checks
//!
//! Env: SIGMAOS_CEPH_CONF (default /etc/ceph/ceph.conf).

use std::path::PathBuf;
use std::process::ExitCode;

use ceph::{default_conf_path, load, CephConf};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-ceph: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-ceph <show|sections|get|get-all|set|unset|add-section|del-section|daemons|validate> ... [--conf PATH]");
    ExitCode::from(2)
}

/// Split trailing `--conf PATH` from args.
fn split_conf(args: &[String]) -> (Vec<String>, PathBuf) {
    let mut rest = Vec::new();
    let mut conf = default_conf_path();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--conf" && i + 1 < args.len() {
            conf = PathBuf::from(&args[i + 1]);
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    (rest, conf)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = raw.first() else {
        return usage();
    };
    let (args, conf_path) = split_conf(&raw[1..]);
    let read_only = matches!(
        cmd.as_str(),
        "show" | "sections" | "get" | "get-all" | "daemons" | "validate"
    );
    let conf = match load(&conf_path) {
        Ok(c) => c,
        Err(_) if !conf_path.exists() && !read_only => CephConf::default(),
        Err(e) => return fail(format!("{}: {e}", conf_path.display())),
    };
    match cmd.as_str() {
        "show" => {
            print!("{}", conf.render());
            ExitCode::SUCCESS
        }
        "sections" => {
            for s in conf.section_names() {
                println!("{s}");
            }
            ExitCode::SUCCESS
        }
        "get" => {
            let (Some(sec), Some(key)) = (args.first(), args.get(1)) else {
                return usage();
            };
            match conf.get(sec, key) {
                Some(v) => {
                    println!("{v}");
                    ExitCode::SUCCESS
                }
                None => fail(format!("[{sec}] {key}: not set")),
            }
        }
        "get-all" => {
            let (Some(sec), Some(key)) = (args.first(), args.get(1)) else {
                return usage();
            };
            for v in conf.get_all(sec, key) {
                println!("{v}");
            }
            ExitCode::SUCCESS
        }
        "set" => {
            let (Some(sec), Some(key), Some(val)) = (args.first(), args.get(1), args.get(2)) else {
                return usage();
            };
            let mut c = conf;
            c.set(sec, key, val);
            match c.save(&conf_path) {
                Ok(()) => {
                    println!("set [{sec}] {key} = {val}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "unset" => {
            let (Some(sec), Some(key)) = (args.first(), args.get(1)) else {
                return usage();
            };
            let mut c = conf;
            if c.unset(sec, key) {
                match c.save(&conf_path) {
                    Ok(()) => {
                        println!("unset [{sec}] {key}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                }
            } else {
                fail(format!("[{sec}] {key}: not set"))
            }
        }
        "add-section" => {
            let Some(name) = args.first() else {
                return usage();
            };
            let mut c = conf;
            c.sections.entry(name.clone()).or_default();
            match c.save(&conf_path) {
                Ok(()) => {
                    println!("added [{name}]");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "del-section" => {
            let Some(name) = args.first() else {
                return usage();
            };
            let mut c = conf;
            if c.remove_section(name) {
                match c.save(&conf_path) {
                    Ok(()) => {
                        println!("removed [{name}]");
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(e),
                }
            } else {
                fail(format!("[{name}]: no such section"))
            }
        }
        "daemons" => {
            let dtype = args.first().map(String::as_str).unwrap_or("");
            if dtype.is_empty() {
                for t in conf.daemon_types() {
                    println!("{t}");
                }
            } else {
                for d in conf.daemons(dtype) {
                    println!("{d}");
                }
            }
            ExitCode::SUCCESS
        }
        "validate" => {
            let problems = conf.validate();
            if problems.is_empty() {
                println!("OK");
                ExitCode::SUCCESS
            } else {
                for p in &problems {
                    println!("problem: {p}");
                }
                ExitCode::from(1)
            }
        }
        _ => usage(),
    }
}
