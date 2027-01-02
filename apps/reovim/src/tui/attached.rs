//! `reovim tui`: the names on its command line, as the shell means them.
//!
//! The server mirrors a directory of its own, so a name is looked up
//! there by the path it has on this machine. Where the server cannot see
//! that path, its own file of that name is opened and said, or none is.

use std::path::{Path, PathBuf};

use reovim_fs_api::fs_native;
use reovim_kernel_interface::{Op, Out, Rd, Rights};
use reovim_sdk::{decode, encode};

use super::{
    Calls, EDITOR_PREFIX, Error, Fail, Names, ROOT, Remote, cell, expand_home,
    find, hosted, located, ops, run, terminal_input, under, wake,
};

const MIRROR: &str = "/module/fs/root";

/// `reovim tui`: a named Client that can resume a cut link.
pub fn remote(
    socket: &str,
    line: Option<usize>,
    files: &[String],
) -> Result<u8, Fail> {
    if std::env::var("REOVIM_PERF_FRAME_TRACE").as_deref() == Ok("1") {
        return Err(Fail::Cli("frame trace requires the bare editor".into()));
    }
    let credential =
        format!("{EDITOR_PREFIX}{}", std::process::id()).into_bytes();
    let client = Remote::client(socket, credential, None)?;
    let (notifier, waiting) = wake::pair()?;
    let loaded = crate::client::loaded(client)?;
    loaded.host.ask_once();
    let work = work()?;
    let home = std::env::var("HOME").ok().filter(|p| p.starts_with('/'));
    let found =
        Found::of(&loaded.host.own(), work.as_deref(), home.as_deref(), files)?;
    run(
        loaded,
        line,
        Names {
            dir: &found.dir,
            home: found.home,
            files: files
                .iter()
                .zip(&found.paths)
                .map(|(typed, path)| (typed.as_str(), path.as_str()))
                .collect(),
            told: found.told,
        },
        Some(&waiting),
        Some(&notifier),
        &mut |admit| Ok(terminal_input(admit, 0, None)?),
        None,
    )
}

/// The working directory, or `None` where it has been deleted.
pub fn work() -> Result<Option<String>, Fail> {
    match reovim_host::dirs::work() {
        Err(reovim_host::Error::NotFound) => Ok(None),
        work => Ok(Some(work?)),
    }
}

/// What the person is told who starts an editor in no directory.
pub const GONE: &str =
    "The working directory is gone: names start at the server's root";

/// The absolute path here of `file` as it was typed in `work`, without
/// what stands around a reference to a file that is there.
pub fn native(
    work: Option<&str>,
    file: &str,
    home: Option<&str>,
) -> Result<String, Fail> {
    let there = |name| {
        // One with a `..` that leads nowhere is not there either.
        let path = absolute(work, name, home).ok();
        Ok::<_, Fail>(path.filter(|path| Path::new(path).exists()))
    };
    Ok(match find(file, there)? {
        None => match here(file)? {
            path if path == file => absolute(work, file, home)?,
            path => native(work, path, home)?,
        },
        Some((path, "")) => path,
        Some((path, heading)) if heading.starts_with('#') => path + heading,
        Some((path, locator)) => format!("{path}:{locator}"),
    })
}

/// `file` without this host's name in front, for a name nothing has.
fn here(file: &str) -> Result<&str, Fail> {
    let Some((host, path)) = hosted(file) else { return Ok(file) };
    if reovim_host::dirs::host()?.eq_ignore_ascii_case(host) {
        return Ok(path);
    }
    Err(Fail::Cli(format!("\"{path}\" is on the host {host}")))
}

/// The absolute path of `file`: `..` is what the system finds there,
/// above the directory a link leads to, and refused where there is no
/// directory. Any other name stays as typed, so a linked file is opened by
/// its own.
fn absolute(
    work: Option<&str>,
    file: &str,
    home: Option<&str>,
) -> Result<String, Fail> {
    let typed = expand_home(file, home);
    let from = match work {
        _ if typed.starts_with('/') => "",
        Some(work) => work,
        None => {
            let said = format!("{file}: the working directory is gone");
            return Err(Fail::Cli(said));
        }
    };
    let none =
        || Fail::Cli(format!("no directory before \"..\" in \"{file}\""));
    let mut at = PathBuf::from("/");
    for part in from.split('/').chain(typed.split('/')) {
        match part {
            "" | "." => {}
            ".." => at = above(at).ok_or_else(none)?,
            part => at.push(part),
        }
    }
    let path = at.into_os_string().into_string();
    path.map_err(|_| Fail::Cli(format!("{file}: the path is not UTF-8")))
}

/// As the server's own `above`, so that both give a file one name.
fn above(mut at: PathBuf) -> Option<PathBuf> {
    if !at.is_dir() {
        return None;
    }
    if at.is_symlink() {
        at = at.canonicalize().ok()?;
    }
    at.pop();
    Some(at)
}

/// Where the names of one command line are below the server's root.
struct Found {
    dir: String,
    home: Option<String>,
    paths: Vec<String>,
    /// What the person has to know of a name that is not theirs.
    told: Vec<String>,
}

impl Found {
    fn of(
        ctx: &dyn Calls,
        work: Option<&str>,
        home: Option<&str>,
        files: &[String],
    ) -> Result<Self, Fail> {
        let natives = files.iter().map(|file| native(work, file, home));
        let natives: Vec<_> = natives.collect::<Result<_, _>>()?;
        let asked = work.into_iter().chain(home);
        let asked: Vec<_> =
            asked.chain(natives.iter().map(String::as_str)).collect();
        let mut seen = seen(ctx, &asked).into_iter();
        let dir = work.and_then(|_| seen.next()?);
        let home_seen = home.and_then(|_| seen.next()?);
        let mut own = Vec::new();
        let mut paths = Vec::new();
        for (file, native) in files.iter().zip(natives) {
            let typed = expand_home(file, home);
            let path = seen.next().flatten();
            let hidden = path.is_none();
            let theirs = || servers(ctx, file, &typed, &native);
            paths.push(path.map_or_else(theirs, Ok)?);
            own.extend(hidden.then(|| (format!("\"{file}\""), native)));
        }
        let told = match (work, own.as_slice()) {
            (None, _) => Some(GONE.into()),
            (Some(work), []) => dir.is_none().then(|| {
                format!("Names are the server's own: it does not see {work}")
            }),
            (_, own) => Some(owned(own)),
        };
        Ok(Self {
            dir: dir.unwrap_or_default(),
            home: home_seen.map(|home| format!("/{home}")),
            paths,
            told: told.into_iter().collect(),
        })
    }
}

/// One message, as the row holds the last one alone.
fn owned(own: &[(String, String)]) -> String {
    let (files, paths): (Vec<_>, Vec<_>) = own.iter().cloned().unzip();
    let are = if own.len() == 1 { "is" } else { "are" };
    let (files, paths) = (files.join(", "), paths.join(", "));
    format!("{files} {are} the server's own: it does not see {paths}")
}

/// The server's own file, which `file` names where the server does not
/// see `native`. A new file there is refused, and a
/// name that climbs, since the server's root is not where it starts.
fn servers(
    ctx: &dyn Calls,
    file: &str,
    typed: &str,
    native: &str,
) -> Result<String, Fail> {
    let path = under("", typed);
    let own = located(ctx, &path).0;
    if typed.split('/').any(|part| part == "..")
        || cell::resolve(ctx, ROOT, &format!("{MIRROR}/{own}")).is_err()
    {
        let said = format!("{file}: the server does not see {native}");
        return Err(Fail::Cli(said));
    }
    Ok(path)
}

/// The name below the server's root of each absolute path here, or
/// `None` where the server does not see it. A path that is not there yet
/// is judged by the closest directory that is, as a new file's is; one
/// only this machine has is not the server's to open.
fn seen(ctx: &dyn Calls, paths: &[&str]) -> Vec<Option<String>> {
    let there: Vec<_> = paths.iter().map(|path| nearest(path)).collect();
    let asked = there.iter().map(|at| at.unwrap_or_default());
    let Ok(found) = looked_up(ctx, asked) else {
        return paths.iter().map(|_| None).collect();
    };
    let place = |((path, there), rd): ((&&str, Option<&str>), _)| {
        let (there, rd): (_, Result<Rd, Error>) = (there?, rd);
        let place = ops::where_is(ctx, rd.ok()?).ok()?;
        let place = place.strip_prefix(MIRROR)?;
        Some(under("", &format!("{place}{}", &path[there.len()..])))
    };
    paths.iter().zip(there).zip(found).map(place).collect()
}

/// The longest start of `path` that is there.
fn nearest(path: &str) -> Option<&str> {
    let exists =
        |name| Ok::<_, Error>(Path::new(name).exists().then_some(name));
    let file = find(path, exists).ok()?.map_or(path, |(file, _)| file);
    let there = Path::new(file).ancestors().find(|at| at.exists())?;
    there.to_str()
}

/// What the server has at each of `paths`, asked for at once.
fn looked_up<'p>(
    ctx: &dyn Calls,
    paths: impl Iterator<Item = &'p str>,
) -> Result<Vec<Result<Rd, Error>>, Error> {
    let root = cell::resolve(ctx, ROOT, MIRROR)?;
    let h = ctx.open(root, Rights::READ)?;
    let asks = paths.map(|path| Op::Call {
        h,
        api: fs_native::hash(),
        method: 0,
        input: encode(&format!("{path}/")),
    });
    let found =
        ctx.together(asks.collect()).into_iter().map(|reply| match ops::ready(
            reply,
        )? {
            Out::Bytes(rd) => Ok(decode(&rd)?),
            _ => Err(Error::Invalid),
        });
    let found = found.collect();
    ops::close(ctx, h)?;
    Ok(found)
}

#[cfg(test)]
#[path = "attached_tests.rs"]
mod tests;
