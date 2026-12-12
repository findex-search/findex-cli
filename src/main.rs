//! `findex`: the command-line Client.
//!
//! - `findex login <server-url> <user>`: log in with a password (asked, or `FINDEX_PASSWORD`) and
//!   save the API Token (owner-only config file); `findex login <server-url> <api-token>` saves a
//!   token made elsewhere. `findex logout` forgets it.
//! - `findex [search] [--sort name|size|date_modified] [--desc] [-n N] [--bookmark NAME]
//!   [--filter NAME] WORDS...`: print full paths (a saved Bookmark or Filter narrows the search).
//! - `findex get [--to DIR] [-n N] WORDS...`: download matching Files from their Devices.
//! - `findex sources`: Devices and Volumes. `findex properties <device> <volume>`: a Volume's
//!   Volume Properties. `findex bookmarks`, `findex filters`: saved ones.
//! - `findex aliases install <dir>`: add Tool Aliases `locate`, `plocate`, `mlocate`, `es` to `<dir>`
//!   (symlinks; copies on Windows). Put `<dir>` first in `PATH` only if findex should answer them.
//!
//! Called through a Tool Alias, it accepts that tool's syntax (see `tools`).

mod api;
mod commands;
mod tools;

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

const ALIASES: [&str; 4] = ["locate", "plocate", "mlocate", "es"];

fn run(plan: &tools::Plan) -> anyhow::Result<()> {
    let client = api::Client::load()?;
    let (total, paths) = client.search(&plan.search)?;
    let mut out = std::io::stdout().lock();
    if plan.count_only {
        writeln!(out, "{total}")?;
        return Ok(());
    }
    let sep: &[u8] = if plan.nul { b"\0" } else { b"\n" };
    for p in paths {
        out.write_all(p.as_bytes())?;
        out.write_all(sep)?;
    }
    Ok(())
}

fn native(args: &[String]) -> anyhow::Result<()> {
    let (cmd, rest) = args
        .split_first()
        .map_or(("search", &[][..]), |(c, r)| (c.as_str(), r));
    match cmd {
        "login" => commands::login(rest),
        "logout" => commands::logout(),
        "get" => commands::get(rest),
        "sources" => commands::sources(),
        "properties" => commands::properties(rest),
        "bookmarks" => commands::list("bookmarks"),
        "filters" => commands::list("filters"),
        "aliases" => {
            let [action, dir] = rest else {
                anyhow::bail!("usage: findex aliases install <dir>");
            };
            anyhow::ensure!(action == "install", "usage: findex aliases install <dir>");
            install_aliases(Path::new(dir))
        }
        "search" => search(rest),
        _ => search(args),
    }
}

fn search(args: &[String]) -> anyhow::Result<()> {
    let mut plan = tools::Plan {
        search: api::Search::default(),
        count_only: false,
        nul: false,
    };
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sort" => {
                plan.search.sort = match it.next().map(String::as_str) {
                    Some("size") => "size",
                    Some("date_modified" | "date") => "date_modified",
                    Some("name") => "name",
                    other => anyhow::bail!(
                        "--sort name|size|date_modified (got {})",
                        other.unwrap_or("nothing")
                    ),
                };
            }
            "--desc" => plan.search.descending = true,
            "-n" => {
                plan.search.count = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .context("-n needs a number")?;
            }
            "-c" | "--count" => plan.count_only = true,
            "--bookmark" | "--filter" => {
                let key = if a == "--bookmark" {
                    "bookmarks"
                } else {
                    "filters"
                };
                let name = it.next().with_context(|| format!("{a} needs a name"))?;
                words.push(commands::saved_query(key, name)?);
            }
            w => words.push(w.to_owned()),
        }
    }
    anyhow::ensure!(
        !words.is_empty(),
        "usage: findex [search] WORDS... (see `findex --help` in the crate docs)"
    );
    plan.search.text = words.join(" ");
    run(&plan)
}

fn install_aliases(dir: &Path) -> anyhow::Result<()> {
    let me = std::env::current_exe().context("locate own executable")?;
    std::fs::create_dir_all(dir)?;
    for name in ALIASES {
        let target: PathBuf = dir.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        });
        if target.exists() {
            println!("skipped {} (exists)", target.display());
            continue;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&me, &target)?;
        #[cfg(not(unix))]
        std::fs::copy(&me, &target)?;
        println!("added {}", target.display());
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args();
    let argv0 = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let called_as = Path::new(&argv0)
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match called_as.as_str() {
        "locate" | "plocate" | "mlocate" => run(&tools::locate(&rest)?),
        "es" => run(&tools::es(&rest)?),
        _ => native(&rest),
    }
}
