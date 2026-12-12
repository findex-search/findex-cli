//! Commands beyond plain search: logging in and out, fetching Files, Sources, Bookmarks and
//! Filters (the same ones the Web UI, desktop and Android apps show).

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde_json::Value;

use crate::api;

/// `findex login <server-url> <api-token>` or `findex login <server-url> <user>` (asks for the
/// password, or reads `FINDEX_PASSWORD`).
pub(crate) fn login(rest: &[String]) -> anyhow::Result<()> {
    let [url, who] = rest else {
        anyhow::bail!("usage: findex login <server-url> <user>   (or <server-url> <api-token>)");
    };
    let path = if who.starts_with("fdx_") {
        api::Client::save(url, who)?
    } else {
        let password = if let Ok(p) = std::env::var("FINDEX_PASSWORD") {
            p
        } else {
            eprint!("Password for {who}: ");
            std::io::stderr().flush()?;
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            line.trim_end_matches(['\r', '\n']).to_owned()
        };
        api::Client::login(url, who, &password)?
    };
    println!("logged in; saved to {}", path.display());
    Ok(())
}

/// `findex logout`: forgets the saved connection (the token stays valid on the Server until an
/// admin revokes it).
pub(crate) fn logout() -> anyhow::Result<()> {
    let path = api::config_path()?;
    match std::fs::remove_file(&path) {
        Ok(()) => println!("removed {}", path.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("not logged in"),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// A remote name as a plain local file name: no folders, drive letters or `..`.
pub(crate) fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    if clean.is_empty() {
        "file".into()
    } else {
        clean.to_owned()
    }
}

/// `findex get [--to DIR] [-n N] WORDS...`: downloads the matching Files (the first one unless
/// `-n` says more) from their Devices into DIR (default: the current folder).
pub(crate) fn get(rest: &[String]) -> anyhow::Result<()> {
    let mut dir = PathBuf::from(".");
    let mut max = 1usize;
    let mut words = Vec::new();
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--to" => dir = PathBuf::from(it.next().context("--to needs a folder")?),
            "-n" => {
                max = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .context("-n needs a number")?;
            }
            w => words.push(w.to_owned()),
        }
    }
    anyhow::ensure!(
        !words.is_empty(),
        "usage: findex get [--to DIR] [-n N] WORDS..."
    );
    let client = api::Client::load()?;
    let search = api::Search {
        text: format!("file: {}", words.join(" ")),
        count: max,
        ..api::Search::default()
    };
    let (total, results) = client.search_raw(&search)?;
    anyhow::ensure!(!results.is_empty(), "no file matches");
    if total > max as u64 {
        eprintln!("{total} files match; fetching the first {max} (use -n to get more)");
    }
    std::fs::create_dir_all(&dir)?;
    for r in &results {
        let dest = free_name(&dir, &safe_name(r["name"].as_str().unwrap_or_default()));
        match client.download(r, &dest) {
            Ok(n) => println!("{} ({n} bytes) <- {}", dest.display(), api::full_path(r)),
            Err(e) => {
                let _ = std::fs::remove_file(&dest);
                eprintln!("{}: {e:#}", api::full_path(r));
            }
        }
    }
    Ok(())
}

/// `name`, or `name (1)`, `name (2)` … if it exists in `dir`.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_owned(), format!(".{e}")),
        _ => (name.to_owned(), String::new()),
    };
    (0..10_000)
        .map(|n| {
            if n == 0 {
                dir.join(name)
            } else {
                dir.join(format!("{stem} ({n}){ext}"))
            }
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(name))
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    #[allow(clippy::cast_precision_loss, reason = "display only")]
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// `findex sources`: Devices, their state and Volumes with item counts and sizes.
pub(crate) fn sources() -> anyhow::Result<()> {
    let v = api::Client::load()?.get_json("sources")?;
    let mut out = std::io::stdout().lock();
    for d in v["devices"].as_array().into_iter().flatten() {
        let vols = d["volumes"].as_array().cloned().unwrap_or_default();
        let items: u64 = vols.iter().filter_map(|x| x["items"].as_u64()).sum();
        let size: u64 = vols.iter().filter_map(|x| x["size"].as_u64()).sum();
        let state = d["state"]
            .as_str()
            .or_else(|| d["availability"].as_str())
            .unwrap_or("");
        writeln!(
            out,
            "{}  ({}, {state})  {items} items  {}",
            d["name"].as_str().unwrap_or(""),
            d["owner"].as_str().unwrap_or(""),
            human(size)
        )?;
        for vol in &vols {
            let roots: Vec<&str> = vol["index_roots"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let label = if roots.is_empty() {
                vol["mount_point"].as_str().unwrap_or("").to_owned()
            } else {
                roots.join(", ")
            };
            let hidden = if vol["hidden"].as_bool() == Some(true) {
                "  hidden from search"
            } else {
                ""
            };
            writeln!(
                out,
                "    {}  {} items  {}{hidden}",
                label.trim_start_matches(r"\\?\"),
                vol["items"].as_u64().unwrap_or(0),
                human(vol["size"].as_u64().unwrap_or(0))
            )?;
        }
    }
    Ok(())
}

/// `findex properties <device> <volume>`: one Volume's Volume Properties, one `key<TAB>value`
/// line each in key order, raw values (bytes, °C …) as the Agent reported them; times as Unix ns.
/// `<volume>` is the Volume id, an Index Root or the Mount Point.
pub(crate) fn properties(args: &[String]) -> anyhow::Result<()> {
    let [device, volume] = args else {
        anyhow::bail!("usage: findex properties <device> <volume id | index root | mount point>");
    };
    let v = api::Client::load()?.get_json("sources")?;
    let dev = v["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["name"].as_str() == Some(device.as_str()))
        .ok_or_else(|| anyhow::anyhow!("no Device named {device}"))?;
    let plain = |s: &str| {
        s.trim_start_matches(r"\\?\")
            .trim_end_matches(['/', '\\'])
            .to_owned()
    };
    let want = plain(volume);
    let vol = dev["volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| {
            x["volume_id"]
                .as_i64()
                .is_some_and(|id| id.to_string() == *volume)
                || x["mount_point"].as_str().is_some_and(|m| plain(m) == want)
                || x["index_roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|r| plain(r) == want)
        })
        .ok_or_else(|| anyhow::anyhow!("no Volume {volume} on {device}"))?;
    let mut out = std::io::stdout().lock();
    for (key, p) in vol["properties"].as_object().into_iter().flatten() {
        let value = match &p["value"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        writeln!(out, "{key}\t{value}")?;
    }
    Ok(())
}

/// A saved list (`bookmarks` or `filters`), as the other clients store it.
fn pref(key: &str) -> anyhow::Result<Vec<Value>> {
    Ok(api::Client::load()?
        .get_json(&format!("prefs/{key}"))?
        .as_array()
        .cloned()
        .unwrap_or_default())
}

/// `findex bookmarks` / `findex filters`: lists them with what they search for.
pub(crate) fn list(key: &str) -> anyhow::Result<()> {
    let mut out = std::io::stdout().lock();
    for p in pref(key)? {
        let search = if key == "filters" {
            p["search"].as_str().unwrap_or("").to_owned()
        } else {
            ["filter", "location", "query"]
                .iter()
                .filter_map(|k| p[*k].as_str())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        writeln!(out, "{}\t{search}", p["name"].as_str().unwrap_or(""))?;
    }
    Ok(())
}

/// The Query of a saved Bookmark or Filter, found by name (case-insensitive).
pub(crate) fn saved_query(key: &str, name: &str) -> anyhow::Result<String> {
    let found = pref(key)?
        .into_iter()
        .find(|p| {
            p["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .with_context(|| {
            format!(
                "no {} named {name:?} (see `findex {key}`)",
                &key[..key.len() - 1]
            )
        })?;
    Ok(if key == "filters" {
        found["search"].as_str().unwrap_or("").to_owned()
    } else {
        ["filter", "location", "query"]
            .iter()
            .filter_map(|k| found[*k].as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_sizes() {
        assert_eq!(safe_name(r"..\..\x.bat"), "x.bat");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(human(512), "512 B");
        assert_eq!(human(1536), "1.5 KB");
        let dir = std::env::temp_dir().join(format!("findex-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("a.txt"), b"x").expect("write");
        assert_eq!(free_name(&dir, "a.txt"), dir.join("a (1).txt"));
        assert_eq!(free_name(&dir, "b"), dir.join("b"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
