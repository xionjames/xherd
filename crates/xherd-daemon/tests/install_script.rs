//! The install script (`deploy/install/install.sh`, R-1313): a stamped copy is
//! piped into `sh` (and `bash`, `busybox sh` when found) with a temporary
//! `HOME`, a `PATH` of only the tools it needs, and fake `uname`, `curl`,
//! `wget`, `git`, `tmux` and `sudo`. The fake downloader serves a local release folder by file
//! name; nothing touches the network.

use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SCRIPT: &str = include_str!("../../../deploy/install/install.sh");
const PLACEHOLDER: &str = "version='@VERSION@'";
const VERSION: &str = "1.2.3";
const LINUX: &str = "x86_64-unknown-linux-musl";
const NEW: &str = "#!/bin/sh\necho new\n";
const OLD: &str = "#!/bin/sh\necho old\n";

fn shells() -> Vec<Vec<String>> {
    let mut v = vec![vec!["/bin/sh".to_string()]];
    for (names, args) in [
        (["/bin/bash", "/usr/bin/bash"], &[][..]),
        (["/bin/busybox", "/usr/bin/busybox"], &["sh"][..]),
    ] {
        if let Some(p) = names.iter().find(|p| Path::new(p).exists()) {
            let mut argv = vec![p.to_string()];
            argv.extend(args.iter().map(|a| a.to_string()));
            v.push(argv);
        }
    }
    v
}

fn which(tool: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin", "/usr/local/bin"]
        .iter()
        .map(|d| Path::new(d).join(tool))
        .find(|p| p.exists())
}

struct Env {
    _tmp: tempfile::TempDir,
    base: PathBuf,
    home: PathBuf,
    /// The whole `PATH` the script runs with.
    bin: PathBuf,
    /// The files the fake downloader serves.
    release: PathBuf,
}

struct Out {
    code: i32,
    stderr: String,
}

fn fake_tool(bin: &Path, name: &str, body: &str) {
    let p = bin.join(name);
    let _ = std::fs::remove_file(&p);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fake `curl` / `wget`: logs the URL and copies the release file of the
/// same name to the `-o` / `-O` argument.
fn downloader(e: &Env, name: &str) {
    let body = format!(
        "out= url=\nwhile [ $# -gt 0 ]; do\n\
         case $1 in -o|-O) out=$2; shift ;; *) url=$1 ;; esac\nshift\ndone\n\
         printf '{name} %s\\n' \"$url\" >>'{log}'\n\
         cp '{release}'/\"${{url##*/}}\" \"$out\"",
        log = e.base.join("urls").display(),
        release = e.release.display(),
    );
    fake_tool(&e.bin, name, &body);
}

fn uname(e: &Env, system: &str, machine: &str) {
    fake_tool(
        &e.bin,
        "uname",
        &format!("case $1 in -s) echo '{system}' ;; -m) echo '{machine}' ;; esac"),
    );
}

fn tmux(e: &Env, says: &str) {
    fake_tool(&e.bin, "tmux", &format!("echo '{says}'"));
}

fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    // A space in HOME: every path must be quoted.
    let home = base.join("ho me");
    let bin = base.join("bin");
    let release = base.join("release");
    for d in [&home, &bin, &release, &base.join("tmp")] {
        std::fs::create_dir_all(d).unwrap();
    }
    for t in ["chmod", "cp", "gzip", "mkdir", "mv", "rm", "tar"] {
        symlink(which(t).unwrap(), bin.join(t)).unwrap();
    }
    // macOS `mktemp -d` ignores TMPDIR: a fixed template shows what is left.
    fake_tool(
        &bin,
        "mktemp",
        &format!(
            "exec '{}' -d '{}'",
            which("mktemp").unwrap().display(),
            base.join("tmp/XXXXXX").display()
        ),
    );
    match which("sha256sum") {
        Some(p) => symlink(p, bin.join("sha256sum")).unwrap(),
        // Perl's `shasum` does not run through a link.
        None => fake_tool(
            &bin,
            "shasum",
            &format!("exec '{}' \"$@\"", which("shasum").unwrap().display()),
        ),
    }
    let e = Env {
        _tmp: tmp,
        base,
        home,
        bin,
        release,
    };
    uname(&e, "Linux", "x86_64");
    downloader(&e, "curl");
    fake_tool(&e.bin, "git", "exit 0");
    tmux(&e, "tmux 3.5a");
    fake_tool(
        &e.bin,
        "sudo",
        &format!(": >'{}'", e.base.join("sudo-ran").display()),
    );
    publish(&e, VERSION, LINUX);
    e
}

/// The command that prints a file's sha256 on this computer.
fn sha_command() -> Command {
    if let Some(p) = which("sha256sum") {
        return Command::new(p);
    }
    let mut c = Command::new(which("shasum").unwrap());
    c.args(["-a", "256"]);
    c
}

/// The sha256 of `file`, as the release workflow's `.sha256` holds it.
fn sum(file: &Path) -> String {
    let o = sha_command().arg(file).output().unwrap();
    assert!(o.status.success());
    let out = String::from_utf8(o.stdout).unwrap();
    out.split_whitespace().next().unwrap().to_string()
}

/// Puts an archive and its `.sha256` in the release folder, laid out as
/// `.github/workflows/release.yml` makes them.
fn publish(e: &Env, version: &str, target: &str) {
    let name = format!("xherd-{version}-{target}");
    let stage = e.base.join("stage");
    std::fs::create_dir_all(stage.join(&name)).unwrap();
    std::fs::write(stage.join(&name).join("xherd"), NEW).unwrap();
    let archive = e.release.join(format!("{name}.tar.gz"));
    let status = Command::new("tar")
        .arg("-C")
        .arg(&stage)
        .arg("-czf")
        .arg(&archive)
        .arg(&name)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(
        e.release.join(format!("{name}.tar.gz.sha256")),
        format!("{}  {name}.tar.gz\n", sum(&archive)),
    )
    .unwrap();
}

fn stamped() -> String {
    assert_eq!(SCRIPT.matches(PLACEHOLDER).count(), 1);
    SCRIPT.replace(PLACEHOLDER, &format!("version='{VERSION}'"))
}

/// Pipes `script` into the shell, as `curl … | sh` does.
fn pipe(e: &Env, shell: &[String], script: &str, env: &[(&str, &str)]) -> Out {
    let mut c = Command::new(&shell[0]);
    c.args(&shell[1..])
        .env_clear()
        .env("HOME", &e.home)
        .env("PATH", &e.bin)
        .current_dir(&e.base)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().unwrap();
    // A shell that stops early closes the pipe.
    let _ = child.stdin.take().unwrap().write_all(script.as_bytes());
    let o = child.wait_with_output().unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn install(e: &Env, env: &[(&str, &str)]) -> Out {
    pipe(e, &shells()[0], &stamped(), env)
}

fn urls(e: &Env) -> Vec<String> {
    std::fs::read_to_string(e.base.join("urls"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<String> = entries
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn assert_installed(e: &Env, o: &Out, dir: &Path) {
    assert_eq!(o.code, 0, "{}", o.stderr);
    let bin = dir.join("xherd");
    assert_eq!(std::fs::read_to_string(&bin).unwrap(), NEW);
    let mode = std::fs::metadata(&bin).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(names(dir), ["xherd"], "temporary files left");
    assert!(names(&e.base.join("tmp")).is_empty());
}

/// Exit 1 with `message`, no temporary files left.
fn assert_stopped(e: &Env, o: &Out, message: &str) {
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains(message), "{}", o.stderr);
    assert!(o.stderr.lines().any(|l| l.starts_with("xherd: ")));
    assert!(names(&e.base.join("tmp")).is_empty());
}

fn default_dir(e: &Env) -> PathBuf {
    e.home.join(".local/bin")
}

/// Puts an older `xherd` in the default directory.
fn older(e: &Env) -> PathBuf {
    let bin = default_dir(e).join("xherd");
    std::fs::create_dir_all(default_dir(e)).unwrap();
    std::fs::write(&bin, OLD).unwrap();
    bin
}

/// The release writes its version on the line the script has.
#[test]
fn the_release_stamps_the_placeholder_line() {
    let workflow = include_str!("../../../.github/workflows/release.yml");
    assert!(workflow.contains(&format!("s/^{PLACEHOLDER}\\$/")));
    assert!(SCRIPT.lines().any(|l| l == PLACEHOLDER));
}

#[test]
fn installs_with_every_shell() {
    for shell in shells() {
        let e = setup();
        let o = pipe(&e, &shell, &stamped(), &[]);
        assert_installed(&e, &o, &default_dir(&e));
        let base = "https://github.com/xionjames/xherd/releases/download";
        let archive = format!("{base}/v{VERSION}/xherd-{VERSION}-{LINUX}.tar.gz");
        assert_eq!(
            urls(&e),
            [format!("curl {archive}"), format!("curl {archive}.sha256")],
            "{shell:?}"
        );
    }
}

#[test]
fn every_system_and_processor_gets_its_archive() {
    for (system, machine, target) in [
        ("Linux", "x86_64", LINUX),
        ("Linux", "amd64", LINUX),
        ("Linux", "aarch64", "aarch64-unknown-linux-musl"),
        ("Darwin", "x86_64", "x86_64-apple-darwin"),
        ("Darwin", "arm64", "aarch64-apple-darwin"),
    ] {
        let e = setup();
        uname(&e, system, machine);
        publish(&e, VERSION, target);
        let o = install(&e, &[]);
        assert_installed(&e, &o, &default_dir(&e));
        assert!(
            urls(&e)[0].ends_with(&format!("xherd-{VERSION}-{target}.tar.gz")),
            "{system} {machine}: {:?}",
            urls(&e)
        );
    }
}

#[test]
fn other_systems_install_nothing() {
    for (system, machine, message) in [
        ("FreeBSD", "x86_64", "no build for FreeBSD"),
        ("MINGW64_NT-10.0", "x86_64", "no build for MINGW64_NT-10.0"),
        ("Linux", "armv7l", "no build for armv7l"),
    ] {
        let e = setup();
        uname(&e, system, machine);
        let o = install(&e, &[]);
        assert_stopped(&e, &o, message);
        assert!(urls(&e).is_empty());
        assert!(names(&e.home).is_empty());
    }
}

#[test]
fn the_user_names_the_version_and_the_directory() {
    for given in ["0.9.0-rc.1", "v0.9.0-rc.1"] {
        let e = setup();
        publish(&e, "0.9.0-rc.1", LINUX);
        let dir = e.base.join("my tools");
        let o = install(
            &e,
            &[
                ("XHERD_INSTALL_VERSION", given),
                ("XHERD_INSTALL_DIR", dir.to_str().unwrap()),
            ],
        );
        assert_installed(&e, &o, &dir);
        assert!(urls(&e)[0].contains("/v0.9.0-rc.1/xherd-0.9.0-rc.1-"));
        assert!(names(&e.home).is_empty());
    }
    // A relative directory is taken from where the command runs, and needs no
    // HOME.
    let e = setup();
    let o = install(&e, &[("XHERD_INSTALL_DIR", "here"), ("HOME", "")]);
    assert_installed(&e, &o, &e.base.join("here"));
}

#[test]
fn a_bad_version_or_none_is_refused() {
    let e = setup();
    for bad in ["1.0/../..", "1 0", "v"] {
        let o = install(&e, &[("XHERD_INSTALL_VERSION", bad)]);
        assert_stopped(&e, &o, "not a version");
    }
    // A copy from the repository carries no version.
    let o = pipe(&e, &shells()[0], SCRIPT, &[]);
    assert_stopped(&e, &o, "set XHERD_INSTALL_VERSION");
    assert!(urls(&e).is_empty());
    let o = pipe(
        &e,
        &shells()[0],
        SCRIPT,
        &[("XHERD_INSTALL_VERSION", VERSION)],
    );
    assert_installed(&e, &o, &default_dir(&e));
}

#[test]
fn replaces_an_older_binary() {
    let e = setup();
    older(&e);
    let o = install(&e, &[]);
    assert_installed(&e, &o, &default_dir(&e));
}

#[test]
fn a_bad_download_installs_nothing() {
    let archive = format!("xherd-{VERSION}-{LINUX}.tar.gz");
    let sha = format!("{archive}.sha256");
    let zeros = format!("{}  {archive}\n", "0".repeat(64));
    for (file, content, message) in [
        (&sha, Some(zeros.as_str()), "checksum mismatch"),
        (&sha, Some("<html>\n"), "does not hold a sha256"),
        (&sha, Some(""), "checksum file is empty"),
        (&sha, None, "download failed"),
        (&archive, None, "download failed"),
        (&archive, Some("damaged"), "checksum mismatch"),
    ] {
        let e = setup();
        let bin = older(&e);
        let path = e.release.join(file);
        match content {
            Some(c) => std::fs::write(&path, c).unwrap(),
            None => std::fs::remove_file(&path).unwrap(),
        }
        let o = install(&e, &[]);
        assert_stopped(&e, &o, message);
        assert_eq!(std::fs::read_to_string(bin).unwrap(), OLD);
        assert_eq!(names(&default_dir(&e)), ["xherd"]);
    }
}

#[test]
fn a_missing_tool_stops_before_downloading() {
    let e = setup();
    for t in ["sha256sum", "shasum"] {
        let _ = std::fs::remove_file(e.bin.join(t));
    }
    let o = install(&e, &[]);
    assert_stopped(&e, &o, "sha256sum or shasum is needed");

    let e = setup();
    std::fs::remove_file(e.bin.join("curl")).unwrap();
    let o = install(&e, &[]);
    assert_stopped(&e, &o, "curl or wget is needed");
    assert!(urls(&e).is_empty());
}

#[test]
fn uses_wget_without_curl_and_shasum_without_sha256sum() {
    let e = setup();
    std::fs::remove_file(e.bin.join("curl")).unwrap();
    downloader(&e, "wget");
    // `shasum -a 256` answered by whatever this computer has.
    let real = match which("sha256sum") {
        Some(p) => format!("'{}'", p.display()),
        None => format!("'{}' -a 256", which("shasum").unwrap().display()),
    };
    let _ = std::fs::remove_file(e.bin.join("sha256sum"));
    fake_tool(&e.bin, "shasum", &format!("shift 2\nexec {real} \"$@\""));
    let o = install(&e, &[]);
    assert_installed(&e, &o, &default_dir(&e));
    assert!(urls(&e).iter().all(|u| u.starts_with("wget https://")));
}

#[test]
fn an_unwritable_or_blocked_directory_installs_nothing() {
    let e = setup();
    let dir = e.base.join("locked");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    // Root writes anywhere.
    if std::fs::write(dir.join("probe"), "").is_err() {
        let o = install(&e, &[("XHERD_INSTALL_DIR", dir.to_str().unwrap())]);
        assert_stopped(&e, &o, "cannot write to");
        assert!(names(&dir).is_empty());
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    std::fs::write(e.base.join("file"), "").unwrap();
    let o = install(&e, &[("XHERD_INSTALL_DIR", "file/bin")]);
    assert_stopped(&e, &o, "could not create");

    std::fs::create_dir_all(default_dir(&e).join("xherd")).unwrap();
    let o = install(&e, &[]);
    assert_stopped(&e, &o, "is a directory");
    assert!(names(&default_dir(&e).join("xherd")).is_empty());

    assert!(urls(&e).is_empty());
    assert!(!e.base.join("sudo-ran").exists());
}

#[test]
fn a_cut_off_script_runs_nothing() {
    let script = stamped();
    let script = script.trim_end();
    let last = script.rfind('\n').unwrap() + 1;
    // Some points through the script, then every point of the last line.
    let mut cuts: Vec<usize> = (1..10).map(|i| script.len() * i / 10).collect();
    cuts.extend(last..script.len());
    for shell in shells() {
        let e = setup();
        for &cut in &cuts {
            let mut cut = cut;
            while !script.is_char_boundary(cut) {
                cut -= 1;
            }
            pipe(&e, &shell, &script[..cut], &[]);
            assert!(urls(&e).is_empty(), "{shell:?} ran a script cut at {cut}");
            assert!(names(&e.home).is_empty(), "{shell:?} cut at {cut}");
        }
    }
}

#[test]
fn reports_what_xherd_needs() {
    const OLD_TMUX: &str = "is too old: xherd needs tmux 3.3";
    const UNKNOWN: &str = "could not tell the tmux version";
    for (says, message) in [
        ("tmux 3.3", None),
        ("tmux 3.5a", None),
        ("tmux next-3.4", None),
        ("tmux 4.0", None),
        ("tmux 3.2a", Some(OLD_TMUX)),
        ("tmux 2.9", Some(OLD_TMUX)),
        ("tmux master", Some(UNKNOWN)),
        ("tmux 3", Some(UNKNOWN)),
        ("", Some(UNKNOWN)),
    ] {
        let e = setup();
        tmux(&e, says);
        let o = install(&e, &[]);
        assert_installed(&e, &o, &default_dir(&e));
        match message {
            Some(m) => assert!(o.stderr.contains(m), "{says}: {}", o.stderr),
            None => assert!(!o.stderr.contains("needs"), "{says}: {}", o.stderr),
        }
    }
    let e = setup();
    for t in ["git", "tmux"] {
        std::fs::remove_file(e.bin.join(t)).unwrap();
    }
    let o = install(&e, &[]);
    assert_installed(&e, &o, &default_dir(&e));
    assert!(o.stderr.contains("git is not installed"), "{}", o.stderr);
    assert!(o.stderr.contains("tmux is not installed"), "{}", o.stderr);
}

#[test]
fn says_what_to_type_next() {
    // A first install, the directory not on PATH: the full path.
    let e = setup();
    let o = install(&e, &[]);
    let full = format!("\"{}/xherd\"", default_dir(&e).display());
    assert!(o.stderr.contains("is not on your PATH"), "{}", o.stderr);
    assert!(o.stderr.contains(&format!("start it with: {full} daemon")));
    assert!(o.stderr.contains("http://127.0.0.1:4740/"));
    assert!(!o.stderr.contains("daemon restart"));

    // A replacement, the directory on PATH (with a trailing slash too).
    for slash in ["", "/"] {
        let e = setup();
        older(&e);
        let path = format!("{}{slash}:{}", default_dir(&e).display(), e.bin.display());
        let o = install(&e, &[("PATH", &path)]);
        assert_installed(&e, &o, &default_dir(&e));
        assert!(!o.stderr.contains("PATH"), "{}", o.stderr);
        assert!(o.stderr.contains("restart it: xherd daemon restart"));
        assert!(!o.stderr.contains("start it with"));
    }

    // Another xherd first on PATH: named, and never run.
    let e = setup();
    let mark = e.base.join("other-ran");
    fake_tool(&e.bin, "xherd", &format!(": >'{}'", mark.display()));
    let path = format!("{}:{}", e.bin.display(), default_dir(&e).display());
    let o = install(&e, &[("PATH", &path)]);
    assert_installed(&e, &o, &default_dir(&e));
    let other = e.bin.join("xherd");
    assert!(
        o.stderr
            .contains(&format!("comes first on your PATH: {}", other.display())),
        "{}",
        o.stderr
    );
    let full = format!("\"{}/xherd\"", default_dir(&e).display());
    assert!(o.stderr.contains(&format!("start it with: {full} daemon")));
    assert!(!mark.exists());
}
