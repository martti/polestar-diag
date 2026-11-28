//! Build script: compiles the community DTC dictionary
//! (`docs/dtc-dictionary/*.yaml`) into a static table for `cma::lookup`.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;

#[derive(Deserialize)]
struct DtcEntry {
    code: String,
    // Part of the dictionary schema; not used in the generated table.
    #[serde(default)]
    #[allow(dead_code)]
    default_ecu: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

fn main() {
    let dict_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("docs")
        .join("dtc-dictionary");

    println!("cargo:rerun-if-changed={}", dict_dir.display());

    let mut entries: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();

    for subdir in &["B", "C", "P", "U"] {
        let dir = dict_dir.join(subdir);
        if !dir.exists() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", dir.display());
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "yaml") {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            let Ok(contents) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(dtc): Result<DtcEntry, _> = serde_saphyr::from_str(&contents) else {
                eprintln!("cargo:warning=failed to parse {}", path.display());
                continue;
            };
            if dtc.title.is_some() || dtc.description.is_some() {
                entries.insert(dtc.code, (dtc.title, dtc.description));
            }
        }
    }

    let out_dir = env::var("OUT_DIR").unwrap();
    let out_path = Path::new(&out_dir).join("dtc_dictionary.rs");
    let mut f = fs::File::create(&out_path).unwrap();

    writeln!(f, "/// Auto-generated from docs/dtc-dictionary/*.yaml").unwrap();
    writeln!(
        f,
        "/// Only includes entries with non-null title or description."
    )
    .unwrap();
    writeln!(
        f,
        "pub(crate) fn dictionary_lookup_generated(code: &str) -> Option<(&'static str, &'static str)> {{"
    )
    .unwrap();

    if entries.is_empty() {
        writeln!(f, "    let _ = code;").unwrap();
        writeln!(f, "    None // no descriptions populated yet").unwrap();
    } else {
        writeln!(f, "    match code {{").unwrap();
        for (code, (title, desc)) in &entries {
            let t = title.as_deref().unwrap_or("");
            let d = desc.as_deref().unwrap_or("");
            writeln!(f, "        {:?} => Some(({:?}, {:?})),", code, t, d,).unwrap();
        }
        writeln!(f, "        _ => None,").unwrap();
        writeln!(f, "    }}").unwrap();
    }

    writeln!(f, "}}").unwrap();
}
