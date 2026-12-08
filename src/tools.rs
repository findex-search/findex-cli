//! Front-ends that accept other find tools' syntax (Tool Aliases): `locate`/`plocate`/`mlocate`
//! and voidtools' `es`. Only options findex can honour are accepted; the rest fail clearly
//! instead of returning wrong results.

use crate::api::Search;

/// What a front-end wants printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) search: Search,
    /// Print only the number of matches (`locate -c`).
    pub(crate) count_only: bool,
    /// Separate results with NUL instead of newline (`locate -0`).
    pub(crate) nul: bool,
}

fn number(v: Option<&String>, flag: &str) -> anyhow::Result<usize> {
    v.and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("{flag} needs a number"))
}

/// `locate [-i] [-c] [-l N | -n N | --limit N] [-b] [-0] PATTERN...`. findex matches Names
/// case-insensitively and requires all patterns (plocate's default is also AND).
pub(crate) fn locate(args: &[String]) -> anyhow::Result<Plan> {
    let mut plan = Plan {
        search: Search::default(),
        count_only: false,
        nul: false,
    };
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-i" | "--ignore-case" | "-b" | "--basename" | "-e" | "--existing" => {}
            "-c" | "--count" => plan.count_only = true,
            "-0" | "--null" => plan.nul = true,
            "-l" | "-n" | "--limit" => plan.search.count = number(it.next(), a)?,
            s if s.starts_with("--limit=") => {
                plan.search.count = number(Some(&s[8..].to_owned()), "--limit")?;
            }
            "-r" | "--regex" | "--regexp" => {
                anyhow::bail!("findex: regex search isn't supported yet")
            }
            "-w" | "--wholename" => anyhow::bail!(
                "findex: matching on the whole path isn't supported yet (findex matches file names)"
            ),
            s if s.starts_with('-') && s.len() > 1 => {
                anyhow::bail!("findex: unsupported locate option {s}")
            }
            w => words.push(w.to_owned()),
        }
    }
    anyhow::ensure!(
        !words.is_empty(),
        "usage: locate [-c] [-l N] [-0] PATTERN..."
    );
    // locate's `*`/`?` globs: findex searches substrings, so plain words are what it can match.
    plan.search.text = words
        .iter()
        .map(|w| w.trim_matches('*'))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(plan)
}

/// voidtools `es [-n N] [-sort name|size|date-modified|dm] [-sort-ascending|-sort-descending]
/// [-a-z | -size | -dm …] SEARCH...` (the common subset).
pub(crate) fn es(args: &[String]) -> anyhow::Result<Plan> {
    let mut plan = Plan {
        search: Search::default(),
        count_only: false,
        nul: false,
    };
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.to_ascii_lowercase().as_str() {
            "-n" | "-max-results" => plan.search.count = number(it.next(), a)?,
            "-sort" | "/o" => {
                plan.search.sort = match it.next().map(|s| s.to_ascii_lowercase()).as_deref() {
                    Some("name" | "n") => "name",
                    Some("size" | "s") => "size",
                    Some("date-modified" | "dm" | "date_modified") => "date_modified",
                    other => {
                        anyhow::bail!("findex: unsupported -sort {}", other.unwrap_or("(missing)"))
                    }
                };
            }
            "-sort-descending" => plan.search.descending = true,
            "-sort-ascending" => plan.search.descending = false,
            "-get-result-count" => plan.count_only = true,
            "-r" | "-regex" => anyhow::bail!("findex: regex search isn't supported yet"),
            s if s.starts_with('-') && s.len() > 1 => {
                anyhow::bail!("findex: unsupported es option {a}")
            }
            _ => words.push(a.clone()),
        }
    }
    plan.search.text = words.join(" ");
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn locate_options_map_to_a_search() -> anyhow::Result<()> {
        let p = locate(&v(&["-i", "-l", "5", "-0", "*report*", "2026"]))?;
        assert_eq!(
            (p.search.text.as_str(), p.search.count, p.nul, p.count_only),
            ("report 2026", 5, true, false)
        );
        assert!(locate(&v(&["-c", "x"]))?.count_only);
        assert_eq!(locate(&v(&["--limit=7", "x"]))?.search.count, 7);
        Ok(())
    }

    #[test]
    fn unsupported_options_fail_clearly() {
        assert!(locate(&v(&["-r", "a.*b"])).is_err());
        assert!(locate(&v(&["--wholename", "x"])).is_err());
        assert!(locate(&v(&["-l"])).is_err());
        assert!(locate(&v(&[])).is_err());
        assert!(es(&v(&["-regex", "x"])).is_err());
    }

    #[test]
    fn es_sort_and_count() -> anyhow::Result<()> {
        let p = es(&v(&[
            "-n",
            "10",
            "-sort",
            "dm",
            "-sort-descending",
            "holiday",
            "jpg",
        ]))?;
        assert_eq!(
            (
                p.search.text.as_str(),
                p.search.count,
                p.search.sort,
                p.search.descending
            ),
            ("holiday jpg", 10, "date_modified", true)
        );
        assert!(es(&v(&["-get-result-count", "x"]))?.count_only);
        Ok(())
    }
}
