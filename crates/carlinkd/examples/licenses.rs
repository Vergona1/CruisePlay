//! Prints the licences of every library inside the finished programs, for
//! `deploy/release/pack.sh`. It reads the output of `cargo metadata` from its input:
//!
//! ```sh
//! cargo metadata --format-version 1 --locked --filter-platform aarch64-unknown-linux-gnu \
//!     --features ... | cargo run -p carlinkd --example licenses > licenses.txt
//! ```
//!
//! It ends with an error when a library names no licence, or has a licence that nobody has
//! looked at yet.

#![allow(clippy::print_stdout)] // Its output is the file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::Value;

/// The programs of a release.
const PROGRAMS: [&str; 5] = [
    "carlinkd",
    "carlink-shell",
    "carlink-usb",
    "carlink-apps",
    "carlink-media",
];

/// Licences that let a finished program be passed on when their text comes with it. Of an
/// "OR" one of these is enough, of an "AND" all are needed.
const KNOWN: [&str; 16] = [
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    "MPL-2.0",
    "OFL-1.1",
    "Ubuntu-font-1.0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
];

/// For the few libraries whose package came without the text.
const MIT: &str = "\
Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the \"Software\"), to deal in the Software without restriction, including without
limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so, subject to the following
conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial
portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN
AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
OR OTHER DEALINGS IN THE SOFTWARE.";

const MPL: &str = include_str!("../../../deploy/release/MPL-2.0.txt");

fn main() -> anyhow::Result<()> {
    let meta: Value = serde_json::from_reader(std::io::stdin().lock())
        .context("the input is not the output of cargo metadata")?;
    let packages = inside(&meta)?;
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut without_text = Vec::new();
    println!("CruisePlay contains these libraries. Their licences follow below.\n");
    for p in packages {
        let text = |key: &str| p[key].as_str().unwrap_or_default().to_owned();
        let (name, version, mut license) = (text("name"), text("version"), text("license"));
        // Read by hand: it names none, and its file has the text of ISC.
        if license.is_empty() && name == "webpki" && version == "0.22.4" {
            license = "ISC".to_owned();
        }
        if !allowed(&license) {
            bail!("{name} {version}: look at its licence first: {license:?}");
        }
        let id = format!("{name} {version}");
        let home = if text("repository").is_empty() {
            format!("https://crates.io/crates/{name}")
        } else {
            text("repository")
        };
        println!("{id} | {license} | {home}");
        let manifest = PathBuf::from(text("manifest_path"));
        let found = license_files(manifest.parent().context("no folder")?);
        if found.is_empty() {
            let by: Vec<_> = p["authors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str())
                // The names are part of the notice, the addresses are not.
                .map(|a| a.split('<').next().unwrap_or_default().trim())
                .collect();
            let by = if by.is_empty() {
                format!("the authors of {name}")
            } else {
                by.join(", ")
            };
            // The texts of MIT, MPL and BSD (with OpenH264 itself) are printed below.
            if !["MIT", "MPL-2.0", "BSD-2-Clause"]
                .iter()
                .any(|l| license.contains(l))
            {
                bail!("{id} has no text, and neither do we: {license}");
            }
            without_text.push(format!("{id}: {license}. Copyright (c) {by}"));
        }
        for file in found {
            let bytes = std::fs::read(&file).with_context(|| file.display().to_string())?;
            let content = String::from_utf8_lossy(&bytes)
                .replace("\r\n", "\n")
                .trim()
                .to_owned();
            texts.entry(content).or_default().insert(id.clone());
        }
    }
    println!("\nThe source of each library, with its version, is on https://crates.io.");
    println!("Changed copies of librespot-audio, -connect, -core and -playback are in vendor/ of");
    println!("https://github.com/Vergona1/CruisePlay. The standard library of Rust is inside as");
    println!("well: MIT OR Apache-2.0, https://github.com/rust-lang/rust.");
    if !without_text.is_empty() {
        println!(
            "\nThese come without a text of their own. The licence that they name applies; the"
        );
        println!(
            "one of MIT follows here, those of MPL-2.0 and BSD-2-Clause stand further below.\n"
        );
        without_text.iter().for_each(|l| println!("{l}"));
        println!("\n{MIT}");
        texts.insert(
            MPL.trim().to_owned(),
            BTreeSet::from(["MPL-2.0".to_owned()]),
        );
    }
    for (text, ids) in texts {
        let ids: Vec<_> = ids.into_iter().collect();
        println!("\n{}\n{}\n\n{text}", "=".repeat(78), ids.join(", "));
    }
    Ok(())
}

/// Every package that ends up in one of the programs, in the order of the names. Tools of
/// the build and of the tests are not in there, and neither are our own crates.
fn inside(meta: &Value) -> anyhow::Result<Vec<&Value>> {
    let list = |v: &'static str| meta[v].as_array().with_context(|| format!("no {v}"));
    let packages: HashMap<&str, &Value> = list("packages")?
        .iter()
        .filter_map(|p| Some((p["id"].as_str()?, p)))
        .collect();
    let nodes: HashMap<&str, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .context("no resolve")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let mut open: Vec<&str> = packages
        .iter()
        .filter(|(_, p)| p["source"].is_null())
        .filter(|(_, p)| PROGRAMS.iter().any(|name| p["name"] == *name))
        .map(|(id, _)| *id)
        .collect();
    if open.len() != PROGRAMS.len() {
        bail!("not every program is in the input");
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = open.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dep in nodes[id]["deps"].as_array().into_iter().flatten() {
            let normal = dep["dep_kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null()));
            if normal {
                open.push(dep["pkg"].as_str().context("no pkg")?);
            }
        }
    }
    let mut found: Vec<&Value> = seen
        .into_iter()
        .map(|id| packages[id])
        .filter(|p| {
            !p["name"]
                .as_str()
                .unwrap_or_default()
                .starts_with("carlink")
        })
        .collect();
    found.sort_by_key(|p| (p["name"].as_str(), p["version"].as_str()));
    Ok(found)
}

/// Reads the usual forms: "A OR B", "A AND (B OR C)", "A/B".
fn allowed(expression: &str) -> bool {
    let plain = expression.trim();
    // An outer pair of brackets.
    if let Some(inner) = plain.strip_prefix('(').and_then(|r| r.strip_suffix(')'))
        && split(inner, " OR ").iter().all(|p| balanced(p))
        && balanced(inner)
    {
        return allowed(inner);
    }
    let slashes = plain.replace('/', " OR ");
    let parts = split(&slashes, " OR ");
    if parts.len() > 1 {
        return parts.iter().any(|p| allowed(p));
    }
    let parts = split(plain, " AND ");
    if parts.len() > 1 {
        return parts.iter().all(|p| allowed(p));
    }
    KNOWN.contains(&plain)
}

fn balanced(text: &str) -> bool {
    let mut depth = 0i32;
    for c in text.chars() {
        depth += i32::from(c == '(') - i32::from(c == ')');
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// Splits outside of brackets.
fn split<'a>(text: &'a str, by: &str) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut from = 0;
    for (at, _) in text.match_indices(by) {
        if balanced(&text[from..at]) {
            parts.push(&text[from..at]);
            from = at + by.len();
        }
    }
    parts.push(&text[from..]);
    parts
}

/// The files with licences in the folder of a library, also those of fonts and of C code
/// that it carries.
fn license_files(folder: &Path) -> Vec<PathBuf> {
    fn look(folder: &Path, depth: u8, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for path in entries.flatten().map(|e| e.path()) {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase();
            let is_text = !["RS", "PY", "HTML", "JSON"]
                .iter()
                .any(|e| name.ends_with(&format!(".{e}")));
            if path.is_dir() {
                if depth > 0 {
                    look(&path, depth - 1, found);
                }
            } else if is_text
                && [
                    "LICENSE",
                    "LICENCE",
                    "COPYING",
                    "COPYRIGHT",
                    "NOTICE",
                    "UNLICENSE",
                    "OFL",
                    // Of the fonts of egui, and of a list of Adobe in read-fonts.
                    "UFL.TXT",
                    "HACK-REGULAR.TXT",
                    "EGUI-ICONS.TXT",
                    "GLYPHLIST.TXT",
                ]
                .iter()
                .any(|w| name.contains(w))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    look(folder, 3, &mut found);
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licences_are_read_with_or_and_brackets() {
        for good in [
            "MIT",
            "MIT/Apache-2.0",
            "MIT OR GPL-3.0-only",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "(MIT OR GPL-3.0-only)",
            "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
        ] {
            assert!(allowed(good), "{good}");
        }
        for bad in [
            "",
            "GPL-3.0-only",
            "MIT AND GPL-3.0-only",
            "(MIT OR ISC) AND (GPL-3.0-only OR LGPL-2.1-only)",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }
}
