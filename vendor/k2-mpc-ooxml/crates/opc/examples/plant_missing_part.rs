//! A bad package for testing package checkers: a copy of an xlsx package without one part a
//! relationship targets (`xl/styles.xml` when the package has it, else
//! `xl/worksheets/sheet1.xml`), written with this crate's own writer: that entry removed, every
//! other entry copied raw.
//!
//!   cargo run -q --locked -p k2-mpc-opc --example plant_missing_part -- SRC OUT
//!
//! Before it writes, it checks that a relationship in SRC targets the part; after, it reads OUT
//! back and checks that the part is gone and every other entry's content is SRC's. Exit 0 with
//! one line when all of that holds; 1 with the reason otherwise; 2 on a usage error. Prints no
//! content.

use std::collections::BTreeMap;
use std::process::ExitCode;

use k2_mpc_opc::{name, Change, Limits, OpcPackage};

/// The parts to leave out, in order of preference: the first the package has.
const DROP: [&str; 2] = ["xl/styles.xml", "xl/worksheets/sheet1.xml"];

fn plant(src: &str, out: &str) -> Result<(), String> {
    let limits = Limits::default();
    let bytes = std::fs::read(src).map_err(|e| format!("reading {src}: {e}"))?;
    let p = OpcPackage::open(&bytes, &limits).map_err(|d| format!("{src}: {d}"))?;
    let names: Vec<&str> = p.zip.entries().iter().map(|e| e.name.as_str()).collect();
    let gone = if names.contains(&DROP[0]) {
        DROP[0]
    } else {
        DROP[1]
    };
    if !names.contains(&gone) {
        return Err(format!("{src} has neither {} nor {}", DROP[0], DROP[1]));
    }
    let key = name::key(gone);

    // a relationship must target it, or the copy is not the bad package it claims to be
    let mut targeted = false;
    for (k, part) in &p.parts {
        let Some(source) = name::source_of_rels(k) else {
            continue;
        };
        let rels = p
            .relationships(&source, &limits)
            .map_err(|d| format!("{src}: {}: {d}", part.name))?;
        if rels
            .iter()
            .flat_map(|r| r.list.iter())
            .any(|r| r.target_key(&source).as_deref() == Some(key.as_str()))
        {
            targeted = true;
            break;
        }
    }
    if !targeted {
        return Err(format!("{src}: no relationship targets {gone}"));
    }

    let changes = BTreeMap::from([(key.clone(), Change::Remove)]);
    let written = p.write(&changes).map_err(|d| format!("{src}: {d}"))?;

    // read it back: the part gone, every other entry's content the source's, in its order
    let q = OpcPackage::open(&written, &limits).map_err(|d| format!("the copy: {d}"))?;
    if q.parts.contains_key(&key) {
        return Err(format!("the copy still has {gone}"));
    }
    let want: Vec<(&str, &[u8])> = p
        .zip
        .entries()
        .iter()
        .filter(|e| e.name != gone)
        .map(|e| {
            let c = p.content(&name::key(&e.name)).unwrap_or_default();
            (e.name.as_str(), c)
        })
        .collect();
    let got: Vec<(&str, &[u8])> = q
        .zip
        .entries()
        .iter()
        .map(|e| {
            let c = q.content(&name::key(&e.name)).unwrap_or_default();
            (e.name.as_str(), c)
        })
        .collect();
    if got != want {
        return Err("the copy's other entries differ from the source's".to_owned());
    }

    std::fs::write(out, &written).map_err(|e| format!("writing {out}: {e}"))?;
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [src, out] = args.as_slice() else {
        eprintln!("usage: plant_missing_part SRC OUT");
        return ExitCode::from(2);
    };
    match plant(src, out) {
        Ok(()) => {
            println!("planted: a copy of one corpus file without a part a relationship targets");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("plant_missing_part: {e}");
            ExitCode::FAILURE
        }
    }
}
