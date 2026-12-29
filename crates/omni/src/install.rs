//! `omni install find`: what belongs to omni and comes by itself. For now that
//! is only the agent, which is a program of its own and may be absent.
//!
//! A build comes from the releases of its repository at GitHub, and omni takes
//! it only with a signature of the key that is written here. A checksum beside
//! the build would be of no use: who can change the one can change the other.
//! Nothing that has come is started, and nothing is asked for unless a person
//! has typed the command.
//!
//! In a release `v0.1.0` there are two files for each kind of machine:
//!
//! ```text
//! find-x86_64-linux.tar.gz           bin/findx and whatever it needs
//! find-x86_64-linux.tar.gz.minisig   made with minisign, and its trusted
//!                                    comment is `find 0.1.0 x86_64-linux`
//! ```
//!
//! The comment is under the signature too. So a good build of another program,
//! of another version or for another machine is not taken for this one.

use crate::page::AGENT;
use crate::tell;
use flate2::read::GzDecoder;
use minisign_verify::{PublicKey, Signature};
use std::ffi::OsString;
use std::fmt;
use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tar::EntryType;
use ureq::http::StatusCode;
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::{Agent, Body, ResponseExt};

/// Something that can be installed.
pub struct Extra<'a> {
    /// As it is typed.
    name: &'a str,
    /// As it is called.
    title: &'a str,
    /// The program, in the directory of a version. Without it a build is no
    /// build.
    program: &'a str,
    /// Where its releases are.
    repository: &'a str,
    /// The public key of minisign. None: there is no such key yet, and nothing
    /// can be installed.
    key: Option<&'a str>,
}

pub const FIND: Extra = Extra {
    name: "find",
    title: AGENT,
    program: "bin/findx",
    repository: "https://github.com/mefoxdev/find",
    key: None,
};

/// How a person gets it.
pub const COMMAND: &str = "omni install find";

const KNOWN: [&Extra; 1] = [&FIND];

/// What is allowed to a build. It is signed, but a mistake of the one who has
/// signed it must not fill the disk either.
struct Limits {
    archive: u64,
    unpacked: u64,
    entries: usize,
}

const LIMITS: Limits = Limits {
    archive: 256 << 20,
    unpacked: 1 << 30,
    entries: 10_000,
};
/// The longest signature of minisign is of 11 KB.
const LONGEST_SIGNATURE: u64 = 64 << 10;

/// Three numbers. Nothing else can be the name of a release: it becomes a part
/// of an address and the name of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub [u32; 3]);

impl Version {
    fn parse(text: &str) -> Option<Version> {
        let number = |part: &str| {
            let is_plain = part.bytes().all(|b| b.is_ascii_digit());
            let is_shortest = part == "0" || !part.starts_with('0');
            part.parse().ok().filter(|_| is_plain && is_shortest)
        };
        let mut parts = text.split('.').map(number);
        let version = Version([parts.next()??, parts.next()??, parts.next()??]);
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Version([major, minor, patch]) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// The kind of this machine, as in the names of the builds.
fn machine() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

// ---- where it is kept ----

/// The directory with what is installed, `~/.local/share/omni`:
///
/// ```text
/// find/0.1.0/bin/findx   a version
/// find/now -> 0.1.0      the one in use
/// ```
///
/// A new version is first made whole under another name, and takes the place of
/// the old one when `now` is renamed: there is no moment without a program.
#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}

const NOW: &str = "now";
/// What is not whole yet. It is thrown away by the next command, if this one
/// was interrupted.
const UNFINISHED: &str = "unfinished";

impl Store {
    pub fn of_person() -> Option<Store> {
        let data = match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
            Some(path) if path.is_absolute() => path,
            _ => std::env::home_dir()?.join(".local/share"),
        };
        Some(Store {
            root: data.join("omni"),
        })
    }

    fn place(&self, extra: &Extra) -> PathBuf {
        self.root.join(extra.name)
    }

    /// The version in use. A link without a program behind it is none.
    pub fn installed(&self, extra: &Extra) -> Option<Version> {
        let place = self.place(extra);
        let version = Version::parse(std::fs::read_link(place.join(NOW)).ok()?.to_str()?)?;
        let program = place.join(version.to_string()).join(extra.program);
        is_program(&program).then_some(version)
    }

    /// Only one command changes it at a time.
    fn lock(&self) -> Result<Lock, String> {
        let wrong = |e| format!("нет доступа к {}: {e}", self.root.display());
        std::fs::create_dir_all(&self.root).map_err(wrong)?;
        let root = File::open(&self.root).map_err(wrong)?;
        match root.try_lock() {
            Ok(()) => Ok(Lock(root)),
            Err(TryLockError::WouldBlock) => {
                Err("уже идёт другая установка или удаление, дождитесь её конца".into())
            }
            Err(TryLockError::Error(e)) => Err(wrong(e)),
        }
    }

    /// Throws away all but this version. Only what is ours by its name is
    /// touched.
    fn clean(&self, extra: &Extra, keep: Option<Version>) -> io::Result<()> {
        let entries = match std::fs::read_dir(self.place(extra)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().unwrap_or_default();
            let version = Version::parse(name);
            if name != UNFINISHED && (version.is_none() || version == keep) {
                continue;
            }
            // a link is thrown away and not followed
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    /// Makes this directory the version in use.
    fn put(&self, extra: &Extra, version: Version, new: &Path) -> io::Result<()> {
        let place = self.place(extra);
        let name = version.to_string();
        // one that is there is not in use: nothing would be installed then
        match std::fs::remove_dir_all(place.join(&name)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        std::fs::rename(new, place.join(&name))?;
        let link = place.join(UNFINISHED).join(NOW);
        symlink(&name, &link)?;
        std::fs::rename(link, place.join(NOW))
    }
}

struct Lock(File);

/// It would end with the file too, but a program that is being started at this
/// moment has that file as well.
impl Drop for Lock {
    fn drop(&mut self) {
        _ = self.0.unlock();
    }
}

fn is_program(path: &Path) -> bool {
    let is_it =
        |found: std::fs::Metadata| found.is_file() && found.permissions().mode() & 0o100 != 0;
    std::fs::symlink_metadata(path).is_ok_and(is_it)
}

// ---- where it comes from ----

/// The releases of a repository.
struct Releases<'a> {
    repository: &'a str,
    agent: Agent,
}

impl Releases<'_> {
    fn of<'a>(extra: &Extra<'a>) -> Result<Releases<'a>, String> {
        // only a server in a test has another address
        let is_safe = extra.repository.starts_with("https:");
        let mut config = Agent::config_builder()
            // a redirect must not lead out of TLS
            .https_only(is_safe)
            .http_status_as_error(false)
            // no word of the version, of the machine or of the person
            .user_agent("omni")
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_per_read(Some(Duration::from_secs(30)));
        if is_safe {
            // those the machine trusts, as its other programs do
            let trusted = rustls_native_certs::load_native_certs().certs;
            if trusted.is_empty() {
                return Err("на этой машине нет корневых сертификатов (ca-certificates)".into());
            }
            let trusted: Vec<_> = trusted
                .iter()
                .map(|certificate| Certificate::from_der(certificate).to_owned())
                .collect();
            let tls = TlsConfig::builder()
                .unversioned_rustls_crypto_provider(Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .root_certs(RootCerts::new_with_certs(&trusted));
            config = config.tls_config(tls.build());
        } else {
            config = config.proxy(None);
        }
        Ok(Releases {
            repository: extra.repository,
            agent: config.build().into(),
        })
    }

    /// The last release. None: there is no release at all.
    ///
    /// This address leads to the page of the release, whose name is its tag,
    /// or to the list when that is empty. The API of GitHub would tell the
    /// same, but it answers only 60 times in an hour.
    fn last(&self) -> Result<Option<Version>, String> {
        let address = format!("{}/releases/latest", self.repository);
        let answer = self.agent.head(&address).call();
        let answer = answer.map_err(|e| self.unreachable(&e))?;
        if answer.status() != StatusCode::OK {
            return Err(self.refused(answer.status()));
        }
        let Some((_, tag)) = answer.get_uri().path().split_once("/releases/tag/") else {
            return Ok(None);
        };
        let version = tag.strip_prefix('v').and_then(Version::parse);
        let unknown = || format!("непонятное название выпуска: {}", tag.escape_default());
        version.map(Some).ok_or_else(unknown)
    }

    /// A file of a release. None: it is not there.
    fn file(&self, version: Version, name: &str) -> Result<Option<Body>, String> {
        let address = format!("{}/releases/download/v{version}/{name}", self.repository);
        let answer = self.agent.get(&address).call();
        let answer = answer.map_err(|e| self.unreachable(&e))?;
        match answer.status() {
            StatusCode::OK => Ok(Some(answer.into_body())),
            StatusCode::NOT_FOUND => Ok(None),
            status => Err(self.refused(status)),
        }
    }

    fn unreachable(&self, e: &ureq::Error) -> String {
        format!("нет связи с {}: {e}", self.repository)
    }

    fn refused(&self, status: StatusCode) -> String {
        let hint = match status {
            StatusCode::NOT_FOUND => ". Такого репозитория нет, или он закрыт",
            StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN => {
                ". Сервер просит подождать, попробуйте позже"
            }
            _ => "",
        };
        format!(
            "{} отвечает ошибкой {}{hint}",
            self.repository,
            status.as_u16()
        )
    }
}

// ---- what comes ----

/// Gives no more than it may, and says so: the end of a file must not look the
/// same.
struct Bounded<R> {
    from: R,
    left: u64,
    most: u64,
}

impl<R: Read> Bounded<R> {
    fn new(from: R, most: u64) -> Bounded<R> {
        let left = most;
        Bounded { from, left, most }
    }
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.from.read(buffer)?;
        let left = self.left.checked_sub(count as u64);
        self.left = left.ok_or_else(|| {
            io::Error::other(format!("больше {} МБ, так быть не должно", self.most >> 20))
        })?;
        Ok(count)
    }
}

/// Writes the build down and checks it on the way. An error: it is not from who
/// has the key, or it is not what was asked for.
fn take(
    from: &mut impl Read,
    to: &mut impl Write,
    signature: &str,
    key: &str,
    said: &str,
) -> Result<(), String> {
    let bad = "подпись сборки неверна, она не установлена";
    let key = PublicKey::from_base64(key).map_err(|e| format!("ключ в omni испорчен: {e}"))?;
    let signature = Signature::decode(signature).map_err(|e| format!("{bad}: {e}"))?;
    let check = key.verify_stream(&signature);
    let mut check = check.map_err(|e| format!("{bad}: {e}"))?;
    let mut buffer = vec![0; 1 << 16];
    loop {
        let count = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("сборка не скачалась: {e}")),
        };
        check.update(&buffer[..count]);
        let written = to.write_all(&buffer[..count]);
        written.map_err(|e| format!("сборка не записалась: {e}"))?;
    }
    check.finalize().map_err(|e| format!("{bad}: {e}"))?;
    // only now the comment can be believed
    if signature.trusted_comment() != said {
        return Err(format!(
            "подпись верна, но подписано другое: «{}», а не «{said}». Сборка не установлена",
            signature.trusted_comment().escape_default()
        ));
    }
    Ok(())
}

/// Unpacks into a new directory. There are only files and directories in it, so
/// no name can lead out of it.
fn unpack(archive: impl Read, to: &Path, limits: &Limits) -> Result<(), String> {
    let broken = |e: io::Error| format!("архив сборки не распаковался: {e}");
    let unwritten = |e: io::Error| format!("сборка не записалась: {e}");
    let make = |path: &Path| {
        let mut builder = DirBuilder::new();
        builder.recursive(true).mode(0o755).create(path)
    };
    make(to).map_err(unwritten)?;
    let whole = Bounded::new(GzDecoder::new(archive), limits.unpacked);
    let mut archive = tar::Archive::new(whole);
    for (index, entry) in archive.entries().map_err(broken)?.enumerate() {
        let mut entry = entry.map_err(broken)?;
        if index >= limits.entries {
            return Err(format!("в архиве сборки больше {} файлов", limits.entries));
        }
        let name = entry.path().map_err(broken)?.into_owned();
        let shown = name.display().to_string().escape_default().to_string();
        let mut path = to.to_owned();
        for part in name.components() {
            match part {
                Component::CurDir => {}
                Component::Normal(part) => path.push(part),
                _ => return Err(format!("файл {shown} вне папки сборки")),
            }
        }
        match entry.header().entry_type() {
            EntryType::Directory => make(&path).map_err(unwritten)?,
            EntryType::Regular => {
                if let Some(directory) = path.parent() {
                    make(directory).map_err(unwritten)?;
                }
                let is_program = entry.header().mode().map_err(broken)? & 0o111 != 0;
                let mode = if is_program { 0o755 } else { 0o644 };
                // a name that comes twice is an error
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(mode)
                    .open(&path);
                let mut file = file.map_err(unwritten)?;
                io::copy(&mut entry, &mut file).map_err(broken)?;
                // the old version goes only when this one is on the disk
                file.sync_all().map_err(unwritten)?;
            }
            _ => {
                return Err(format!(
                    "{shown} — не файл и не папка, таких в сборке быть не должно"
                ));
            }
        }
    }
    Ok(())
}

// ---- the commands ----

/// The last release, installed over `old`. None: there is nothing newer.
fn fetch(
    store: &Store,
    extra: &Extra,
    old: Option<Version>,
    limits: &Limits,
    say: &mut dyn FnMut(String),
) -> Result<Option<Version>, String> {
    let (title, name) = (extra.title, extra.name);
    let releases = Releases::of(extra)?;
    let Some(version) = releases.last()? else {
        return Err(format!(
            "сборок {title} ещё нет: в {} нет ни одного выпуска",
            extra.repository
        ));
    };
    match old {
        Some(old) if old == version => return Ok(None),
        // who has the repository and not the key could offer an old mistake
        Some(old) if old > version => {
            return Err(format!(
                "установлен {title} {old}, а последний выпуск старше: {version}. Он не установлен"
            ));
        }
        _ => {}
    }
    let Some(key) = extra.key else {
        return Err(format!(
            "есть выпуск {title} {version}, но в этой сборке omni нет ключа, которым проверяют \
             подпись, а без проверки omni ничего не ставит. Нужен omni новее"
        ));
    };
    let machine = machine();
    let file = format!("{name}-{machine}.tar.gz");
    let missing = |what: &str| format!("в выпуске {title} {version} нет {what} для {machine}");
    let signature = releases.file(version, &format!("{file}.minisig"))?;
    let signature = signature.ok_or_else(|| missing("подписанной сборки"))?;
    let signature = signature
        .into_with_config()
        .limit(LONGEST_SIGNATURE)
        .read_to_string()
        .map_err(|e| format!("подпись не скачалась: {e}"))?;
    let build = releases.file(version, &file)?;
    let build = build.ok_or_else(|| missing("сборки"))?;
    say(match build.content_length() {
        Some(size) => format!("Скачиваю {title} {version}, {:.1} МБ", size as f64 / 1e6),
        None => format!("Скачиваю {title} {version}"),
    });

    let unwritten = |e: io::Error| format!("сборка не записалась: {e}");
    store.clean(extra, old).map_err(unwritten)?;
    let work = store.place(extra).join(UNFINISHED);
    std::fs::create_dir_all(&work).map_err(unwritten)?;
    let archive = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(work.join("archive"));
    let mut archive = archive.map_err(unwritten)?;
    let said = format!("{name} {version} {machine}");
    let mut body = Bounded::new(build.into_reader(), limits.archive);
    take(&mut body, &mut archive, &signature, key, &said)?;
    archive.rewind().map_err(unwritten)?;
    let new = work.join("new");
    unpack(archive, &new, limits)?;
    if !is_program(&new.join(extra.program)) {
        return Err(format!("в сборке нет программы {}", extra.program));
    }
    store.put(extra, version, &new).map_err(unwritten)?;
    Ok(Some(version))
}

/// `verb`: `install`, `update` or `remove`. Gives what is to be said at the end.
fn run(
    verb: &str,
    store: &Store,
    extra: &Extra,
    limits: &Limits,
    say: &mut dyn FnMut(String),
) -> Result<String, String> {
    let (title, name) = (extra.title, extra.name);
    let old = store.installed(extra);
    if verb == "remove" {
        if !store.place(extra).exists() {
            return Ok(format!("{title} не установлен"));
        }
        let _lock = store.lock()?;
        let wrong = |e| format!("{title} удалён не до конца: {e}");
        // from here on it is not installed, whatever happens
        match std::fs::remove_file(store.place(extra).join(NOW)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(wrong(e)),
            _ => {}
        }
        store.clean(extra, None).map_err(wrong)?;
        // what somebody else has put there stays
        for directory in [&store.place(extra), &store.root] {
            _ = std::fs::remove_dir(directory);
        }
        return Ok(match old {
            Some(version) => format!("{title} {version} удалён"),
            None => format!("остатки {title} удалены"),
        });
    }
    match (verb, old) {
        ("install", Some(old)) => {
            return Ok(format!(
                "{title} {old} уже установлен. Обновить: omni update {name}"
            ));
        }
        ("update", None) => {
            return Err(format!(
                "{title} не установлен. Установить: omni install {name}"
            ));
        }
        _ => {}
    }
    let was_there = store.root.exists();
    let _lock = store.lock()?;
    let done = fetch(store, extra, old, limits, say);
    // it is thrown away in any case, and that is not what matters now
    _ = store.clean(extra, store.installed(extra));
    if done.is_err() && old.is_none() {
        _ = std::fs::remove_dir(store.place(extra));
        if !was_there {
            _ = std::fs::remove_dir(&store.root);
        }
    }
    Ok(match (done?, old) {
        (Some(version), Some(old)) => format!("{title} обновлён: {old} → {version}"),
        (Some(version), None) => {
            format!("{title} {version} установлен. Его место в omni — слева")
        }
        (None, Some(old)) => format!("{title} {old} — последняя версия"),
        (None, None) => format!("{title} не установлен"),
    })
}

const HELP: &str = "omni install find   поставить агента Find
omni update find    обновить его
omni remove find    удалить его

Omni работает и без Find. Сборки берутся из выпусков
github.com/mefoxdev/find и ставятся в ~/.local/share/omni.
Без верной подписи omni сборку не поставит.";

/// Whether omni has such a command here.
pub fn is_verb(word: &str) -> bool {
    matches!(word, "install" | "update" | "remove")
}

/// `omni install find` and the others.
pub fn main(verb: &str, words: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<String> = words.map(|w| w.to_string_lossy().into()).collect();
    let extra = match &words[..] {
        [word] if word == "-h" || word == "--help" => {
            tell(HELP);
            return ExitCode::SUCCESS;
        }
        [word] => match KNOWN.iter().find(|extra| extra.name == word) {
            Some(extra) => extra,
            None => {
                let known: Vec<_> = KNOWN.iter().map(|extra| extra.name).collect();
                eprintln!(
                    "omni: {verb} не знает, что такое {word}. Есть только: {}",
                    known.join(", ")
                );
                return ExitCode::from(2);
            }
        },
        _ => {
            eprintln!("omni: после {verb} нужно одно имя\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let done = match Store::of_person() {
        Some(store) => run(verb, &store, extra, &LIMITS, &mut |text| tell(&text)),
        None => Err("неизвестно, где домашняя папка".into()),
    };
    match done {
        Ok(text) => {
            tell(&format!("{}.", capital(&text)));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("omni: {e}.");
            ExitCode::FAILURE
        }
    }
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use minisign::{KeyAlgorithm, KeyPair};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Mutex, MutexGuard};
    use std::time::Instant;

    /// A server that answers as GitHub does, with nothing but what a test has
    /// put there.
    struct Site {
        address: String,
        there: Arc<Mutex<There>>,
    }

    #[derive(Default)]
    struct There {
        /// The tag of the last release.
        last: Option<&'static str>,
        /// By `tag/name`.
        files: HashMap<String, Vec<u8>>,
        /// Answers everything with this.
        broken: Option<&'static str>,
        /// The first lines and the headers of what was asked.
        asked: Vec<String>,
    }

    impl Site {
        fn new() -> Site {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}/who/what", listener.local_addr().unwrap());
            let there = Arc::<Mutex<There>>::default();
            let shown = there.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    _ = answer(stream.unwrap(), &shown);
                }
            });
            Site { address, there }
        }

        fn there(&self) -> MutexGuard<'_, There> {
            self.there.lock().unwrap()
        }

        /// A release with a build for this machine.
        fn release(&self, tag: &'static str, build: &[u8], signature: &str) {
            let mut there = self.there();
            there.last = Some(tag);
            let name = format!("{tag}/find-{}.tar.gz", machine());
            let signature = signature.as_bytes().to_vec();
            there.files.insert(format!("{name}.minisig"), signature);
            there.files.insert(name, build.to_vec());
        }
    }

    fn answer(mut stream: TcpStream, there: &Mutex<There>) -> io::Result<()> {
        let mut lines = BufReader::new(stream.try_clone()?).lines();
        let first = lines.next().unwrap()?;
        let mut asked = first.clone();
        for line in lines.map_while(Result::ok).take_while(|l| !l.is_empty()) {
            asked = format!("{asked}\n{line}");
        }
        let mut there = there.lock().unwrap();
        there.asked.push(asked);
        let path = first.split(' ').nth(1).unwrap();
        let path = path.strip_prefix("/who/what/releases").unwrap_or_default();
        let to = |path: &str| format!("302 Found\r\nLocation: /who/what/releases{path}");
        let (status, body) = match (there.broken, path.strip_prefix("/download/")) {
            (Some(status), _) => (status.into(), None),
            (None, Some(name)) if there.files.contains_key(name) => {
                (to(&format!("/asset/{name}")), None)
            }
            (None, Some(_)) => ("404 Not Found".into(), None),
            (None, None) => match (path, there.last) {
                ("/latest", Some(tag)) => (to(&format!("/tag/{tag}")), None),
                ("/latest", None) => (to(""), None),
                _ => {
                    let name = path.strip_prefix("/asset/").unwrap_or_default();
                    ("200 OK".into(), there.files.get(name))
                }
            },
        };
        let body = body.map_or(&[][..], Vec::as_slice);
        let size = body.len();
        let head =
            format!("HTTP/1.1 {status}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(body)
    }

    /// A home of nobody, gone with the test.
    struct Home(Store);

    impl Home {
        fn new() -> Home {
            static NUMBER: Mutex<u32> = Mutex::new(0);
            let mut number = NUMBER.lock().unwrap();
            *number += 1;
            let name = format!("omni-install-test-{}-{number}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir(&path).unwrap();
            Home(Store {
                root: path.join("omni"),
            })
        }

        /// All the names in it.
        fn all(&self) -> Vec<String> {
            fn look(path: &Path, base: &Path, all: &mut Vec<String>) {
                for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
                    let name = entry.path().strip_prefix(base).unwrap().to_owned();
                    all.push(name.to_str().unwrap().into());
                    if entry.file_type().unwrap().is_dir() {
                        look(&entry.path(), base, all);
                    }
                }
            }
            let mut all = vec![];
            look(&self.0.root, &self.0.root, &mut all);
            all.sort();
            all
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.root.join(name)).unwrap()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(self.0.root.parent().unwrap());
        }
    }

    struct Key {
        pair: KeyPair,
        public: String,
    }

    impl Key {
        fn new(algorithm: KeyAlgorithm) -> Key {
            let pair = KeyPair::generate_unencrypted_keypair(algorithm).unwrap();
            let public = pair.pk.to_base64();
            Key { pair, public }
        }

        fn sign(&self, build: &[u8], said: &str) -> String {
            let signed = minisign::sign(None, &self.pair.sk, build, Some(said), None);
            signed.unwrap().into_string()
        }
    }

    fn said(version: &str) -> String {
        format!("find {version} {}", machine())
    }

    /// A build as a careful person would make it, and then something more.
    fn build(text: &str, more: impl FnOnce(&mut tar::Builder<GzEncoder<Vec<u8>>>)) -> Vec<u8> {
        let mut archive = tar::Builder::new(GzEncoder::new(vec![], Compression::fast()));
        put(&mut archive, EntryType::Directory, "./bin/", 0o755, b"");
        put(
            &mut archive,
            EntryType::Regular,
            "./bin/findx",
            0o755,
            text.as_bytes(),
        );
        put(
            &mut archive,
            EntryType::Regular,
            "share/words",
            0o666,
            b"words",
        );
        more(&mut archive);
        archive.into_inner().unwrap().finish().unwrap()
    }

    /// Any name is written as it is, also a bad one.
    fn put(
        archive: &mut tar::Builder<GzEncoder<Vec<u8>>>,
        kind: EntryType,
        name: &str,
        mode: u32,
        text: &[u8],
    ) {
        let mut header = tar::Header::new_ustar();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(mode);
        header.set_size(text.len() as u64);
        if matches!(kind, EntryType::Symlink | EntryType::Link) {
            header.set_link_name("/etc/passwd").unwrap();
        }
        header.set_cksum();
        archive.append(&header, text).unwrap();
    }

    fn extra<'a>(site: &'a Site, key: Option<&'a str>) -> Extra<'a> {
        Extra {
            repository: &site.address,
            key,
            ..FIND
        }
    }

    fn act(verb: &str, home: &Home, extra: &Extra) -> Result<String, String> {
        run(verb, &home.0, extra, &LIMITS, &mut |_| {})
    }

    #[test]
    fn it_is_installed_updated_and_removed() {
        let (site, home, key) = (Site::new(), Home::new(), Key::new(KeyAlgorithm::Ed25519));
        let find = extra(&site, Some(&key.public));
        let act = |verb: &str| act(verb, &home, &find);
        assert!(act("update").unwrap_err().contains("omni install find"));
        assert!(act("remove").unwrap().contains("не установлен"));
        assert!(site.there().asked.is_empty());
        assert!(act("install").unwrap_err().contains("ещё нет"));
        // a refusal leaves nothing behind
        assert!(!home.0.root.exists());

        // nothing that has come is started
        let trap = home.0.root.with_file_name("started");
        let text = |version| format!("#!/bin/sh\n# {version}\ntouch {}\n", trap.display());
        let first = build(&text("one"), |_| {});
        site.release("v0.9.0", &first, &key.sign(&first, &said("0.9.0")));
        assert!(act("install").unwrap().contains("0.9.0 установлен"));
        let version = home.0.installed(&find);
        assert_eq!(version, Some(Version([0, 9, 0])));
        assert_eq!(home.read("find/now/bin/findx"), text("one"));
        let of = |name: &str| {
            let found = std::fs::metadata(home.0.root.join(name)).unwrap();
            found.permissions().mode() & 0o777
        };
        assert_eq!(of("find/now/bin/findx") & 0o700, 0o700);
        // nobody else may write there, whatever the archive says
        assert_eq!(of("find/now/share/words") & 0o133, 0);
        assert!(act("install").unwrap().contains("omni update find"));
        assert!(act("update").unwrap().contains("последняя версия"));

        // 0.10 comes after 0.9
        let second = build(&text("two"), |_| {});
        site.release("v0.10.0", &second, &key.sign(&second, &said("0.10.0")));
        assert!(act("update").unwrap().contains("0.9.0 → 0.10.0"));
        let there = [
            "find",
            "find/0.10.0",
            "find/0.10.0/bin",
            "find/0.10.0/bin/findx",
            "find/0.10.0/share",
            "find/0.10.0/share/words",
            "find/now",
        ];
        assert_eq!(home.all(), there);
        assert_eq!(home.read("find/now/bin/findx"), text("two"));

        // what is not ours stays
        std::fs::write(home.0.root.join("find/mine"), "").unwrap();
        assert!(act("remove").unwrap().contains("0.10.0 удалён"));
        assert_eq!(home.all(), ["find", "find/mine"]);
        std::fs::remove_file(home.0.root.join("find/mine")).unwrap();
        act("remove").unwrap();
        assert!(!home.0.root.exists());
        assert!(!trap.exists());

        // the server learns the address of who asks, and nothing else
        for asked in &site.there().asked {
            for line in asked.lines().skip(1) {
                let (name, value) = line.split_once(':').unwrap();
                let name = name.to_ascii_lowercase();
                let is_plain = ["host", "accept", "accept-encoding"].contains(&&*name);
                assert!(
                    is_plain || name == "user-agent" && value.trim() == "omni",
                    "{line}"
                );
            }
        }
    }

    /// Whatever is wrong, the version that is there stays, and nothing new.
    #[test]
    fn a_wrong_build_changes_nothing() {
        let (site, home) = (Site::new(), Home::new());
        let [key, other] = [(); 2].map(|()| Key::new(KeyAlgorithm::Ed25519));
        let find = extra(&site, Some(&key.public));
        let good = build("good", |_| {});
        site.release("v0.1.0", &good, &key.sign(&good, &said("0.1.0")));
        act("install", &home, &find).unwrap();
        let before = home.all();
        let next = said("0.2.0");
        let signed = |build: &[u8]| key.sign(build, &next);
        let refuse = |why: &str| {
            let error = act("update", &home, &find).unwrap_err();
            assert!(error.contains(why), "{error}\nand not {why}");
            assert_eq!(home.all(), before, "{error}");
            assert_eq!(home.read("find/now/bin/findx"), "good");
            // the same for who has no version yet
            let empty = Home::new();
            let error = act("install", &empty, &find).unwrap_err();
            assert!(error.contains(why), "{error}\nand not {why}");
            assert!(!empty.0.root.exists());
        };

        // the signature
        site.release("v0.2.0", &good, &other.sign(&good, &next));
        refuse("подпись сборки неверна");
        site.release("v0.2.0", &good, "");
        refuse("подпись сборки неверна");
        site.release("v0.2.0", &good, &"a".repeat(LONGEST_SIGNATURE as usize + 1));
        refuse("подпись не скачалась");
        let mut changed = good.clone();
        *changed.last_mut().unwrap() ^= 1;
        site.release("v0.2.0", &changed, &signed(&good));
        refuse("подпись сборки неверна");
        site.release("v0.2.0", &good[..good.len() - 1], &signed(&good));
        refuse("подпись сборки неверна");
        let words = signed(&good).replace(&next, &said("0.3.0"));
        site.release("v0.2.0", &good, &words);
        refuse("подпись сборки неверна");
        for wrong in [
            said("0.1.0"),
            next.replace("find", "other"),
            next.replace(std::env::consts::ARCH, "m68k"),
            format!("{next} "),
        ] {
            site.release("v0.2.0", &good, &key.sign(&good, &wrong));
            refuse("подписано другое");
        }

        // the archive
        let kinds: [(EntryType, &str, &str); 7] = [
            (EntryType::Regular, "../../outside", "вне папки"),
            (EntryType::Regular, "bin/../../../outside", "вне папки"),
            (EntryType::Regular, "/tmp/omni-outside", "вне папки"),
            (EntryType::Symlink, "link", "не файл и не папка"),
            (EntryType::Link, "link", "не файл и не папка"),
            (EntryType::Fifo, "pipe", "не файл и не папка"),
            (EntryType::Regular, "share/words", "не записалась"),
        ];
        for (kind, name, why) in kinds {
            let bad = build("bad", |archive| put(archive, kind, name, 0o644, b""));
            site.release("v0.2.0", &bad, &signed(&bad));
            refuse(why);
        }
        for (bad, why) in [
            (b"not an archive".to_vec(), "не распаковался"),
            (vec![], "не распаковался"),
            (build("", |_| {})[..60].to_vec(), "не распаковался"),
        ] {
            site.release("v0.2.0", &bad, &signed(&bad));
            refuse(why);
        }
        let mut bare = tar::Builder::new(GzEncoder::new(vec![], Compression::fast()));
        put(&mut bare, EntryType::Regular, "bin/findx", 0o644, b"");
        let bare = bare.into_inner().unwrap().finish().unwrap();
        site.release("v0.2.0", &bare, &signed(&bare));
        refuse("нет программы bin/findx");

        // the release
        site.release("v0.2.0", &good, &signed(&good));
        let file = format!("v0.2.0/find-{}.tar.gz", machine());
        site.there().files.remove(&file);
        refuse("нет сборки для");
        site.there().files.remove(&format!("{file}.minisig"));
        refuse("нет подписанной сборки для");
        for tag in ["0.2.0", "v0.2", "v0.2.0-rc1", "v0.02.0", "v../../x"] {
            site.there().last = Some(tag);
            refuse("непонятное название");
        }
        site.there().broken = Some("429 Too Many Requests");
        refuse("попробуйте позже");
        site.there().broken = Some("404 Not Found");
        refuse("Такого репозитория нет");
        site.there().broken = None;
        site.there().last = None;
        refuse("ещё нет");

        // an old mistake, signed as it should be
        site.release("v0.0.9", &good, &key.sign(&good, &said("0.0.9")));
        let error = act("update", &home, &find).unwrap_err();
        assert!(error.contains("старше") && home.all() == before, "{error}");

        // omni without a key, as it is now
        site.release("v0.2.0", &good, &signed(&good));
        let find = extra(&site, None);
        let error = act("update", &home, &find).unwrap_err();
        assert!(
            error.contains("нет ключа") && home.all() == before,
            "{error}"
        );
        let asked = site.there().asked.last().unwrap().clone();
        assert!(asked.starts_with("HEAD /who/what/releases/tag/"), "{asked}");
    }

    #[test]
    fn a_build_has_its_limits() {
        let (site, home, key) = (Site::new(), Home::new(), Key::new(KeyAlgorithm::Ed25519));
        let find = extra(&site, Some(&key.public));
        let large = build("large", |archive| {
            put(archive, EntryType::Regular, "zeros", 0o644, &[0; 3 << 20]);
        });
        site.release("v0.1.0", &large, &key.sign(&large, &said("0.1.0")));
        let enough = Limits {
            archive: large.len() as u64,
            unpacked: 4 << 20,
            entries: 4,
        };
        for (limits, why) in [
            (
                Limits {
                    archive: enough.archive - 1,
                    ..enough
                },
                "не скачалась: больше",
            ),
            (
                Limits {
                    unpacked: 1 << 20,
                    ..enough
                },
                "больше 1 МБ",
            ),
            (
                Limits {
                    entries: 3,
                    ..enough
                },
                "больше 3 файлов",
            ),
        ] {
            let error = run("install", &home.0, &find, &limits, &mut |_| {}).unwrap_err();
            assert!(error.contains(why), "{error}");
            assert!(!home.0.root.exists());
        }
        run("install", &home.0, &find, &enough, &mut |_| {}).unwrap();
    }

    /// The signatures of minisign 2, and the end of a command that was killed.
    #[test]
    fn what_an_interrupted_command_has_left_is_no_obstacle() {
        let (site, home, key) = (Site::new(), Home::new(), Key::new(KeyAlgorithm::SlhDsa));
        let find = extra(&site, Some(&key.public));
        let good = build("good", |_| {});
        let signature = key.sign(&good, &said("0.1.0"));
        assert!((signature.len() as u64) < LONGEST_SIGNATURE / 4);
        site.release("v0.1.0", &good, &signature);
        let place = home.0.root.join("find");
        for name in ["unfinished/new/bin", "0.1.0/bin", "0.0.1"] {
            std::fs::create_dir_all(place.join(name)).unwrap();
        }
        std::fs::write(place.join("unfinished/archive"), "half").unwrap();
        std::fs::write(place.join("0.1.0/bin/findx"), "half").unwrap();
        // a link to nothing is not a version
        symlink("0.0.1", place.join("now")).unwrap();
        assert_eq!(home.0.installed(&find), None);

        // another command has it now
        let busy = home.0.lock().unwrap();
        for verb in ["install", "remove"] {
            assert!(act(verb, &home, &find).unwrap_err().contains("уже идёт"));
        }
        drop(busy);
        act("install", &home, &find).unwrap();
        assert_eq!(home.read("find/now/bin/findx"), "good");
        assert_eq!(home.all().len(), 7, "{:?}", home.all());
    }

    #[test]
    fn nobody_waits_long_for_a_server_that_is_not_there() {
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/x", nobody.local_addr().unwrap());
        drop(nobody);
        let find = Extra {
            repository: &address,
            ..FIND
        };
        let begun = Instant::now();
        let error = act("install", &Home::new(), &find).unwrap_err();
        assert!(error.contains("нет связи") && error.contains(&address));
        assert!(begun.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_version_is_three_numbers() {
        let version = Version::parse("0.12.345").unwrap();
        assert_eq!(
            (version.0, version.to_string()),
            ([0, 12, 345], "0.12.345".into())
        );
        for text in [
            "",
            ".",
            "1.2",
            "1.2.3.4",
            "1.2.",
            "01.2.3",
            "+1.2.3",
            "1.2.3 ",
            "1.2.99999999999",
            "../..",
            "v1.2.3",
            "1.2.x",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
        // until the person has made a real key nothing can be installed
        assert!(
            FIND.key
                .is_none_or(|key| PublicKey::from_base64(key).is_ok())
        );
        assert!(FIND.repository.starts_with("https://github.com/"));
        assert!(HELP.starts_with(COMMAND) && COMMAND.ends_with(FIND.name));
    }
}
