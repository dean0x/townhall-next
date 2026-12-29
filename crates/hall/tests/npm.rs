//! The launcher of the npm package, with stand-ins for the four programs.

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use support::{Home, Runner};

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const STAND_IN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/npm-stand-in.sh"
);

/// What `uname -s` and `uname -m` say, and the folder of the program for it.
const SYSTEMS: [(&str, &str, &str); 5] = [
    ("Darwin", "arm64", "darwin-arm64"),
    ("Darwin", "x86_64", "darwin-x64"),
    ("Linux", "aarch64", "linux-arm64"),
    ("Linux", "arm64", "linux-arm64"),
    ("Linux", "x86_64", "linux-x64"),
];

fn done<T>(result: std::io::Result<T>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

fn folder(path: PathBuf) -> PathBuf {
    done(fs::create_dir_all(&path));
    path
}

/// A package as npm unpacks it, in a path with spaces.
struct Package {
    home: Home,
    bin: PathBuf,
    tools: PathBuf,
}

impl Package {
    fn new() -> Self {
        let home = Home::new();
        let bin = folder(home.dir().join("a folder/pack/bin"));
        // The copy keeps the mode, so the launcher of the repo must be a program.
        done(fs::copy(
            Path::new(REPO).join("npm/bin/hall"),
            bin.join("hall"),
        ));
        for (_, _, system) in SYSTEMS {
            let program = folder(bin.join(system)).join("hall");
            if !program.exists() {
                done(symlink(STAND_IN, program));
            }
        }
        let tools = folder(home.dir().join("tools"));
        done(symlink(STAND_IN, tools.join("uname")));
        Self { home, bin, tools }
    }

    fn launcher(&self) -> PathBuf {
        self.bin.join("hall")
    }

    /// The shell reads the launcher, so no test starts a file that another test still copies.
    fn command(&self, launcher: &Path) -> Command {
        let mut command = Command::new("/bin/sh");
        command
            .arg(launcher)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.tools.display()))
            .env("SYSTEM", "Linux")
            .env("MACHINE", "x86_64")
            .current_dir(self.home.dir());
        command
    }

    fn run(&self, command: &mut Command) -> (Option<i32>, String) {
        Runner::new(command, &self.home.dir()).end()
    }

    /// The first line of the program that the launcher reached.
    fn reached(&self, system: &str) -> String {
        format!("program {}\n", self.bin.join(system).join("hall").display())
    }
}

#[test]
fn each_system_of_the_file_list_gets_its_program() {
    let package = Package::new();
    for (system, machine, folder) in SYSTEMS {
        let (exit, shown) = package.run(
            package
                .command(&package.launcher())
                .env("SYSTEM", system)
                .env("MACHINE", machine),
        );
        assert_eq!(exit, Some(7), "{system} {machine}: {shown}");
        assert!(shown.starts_with(&package.reached(folder)), "{shown}");
    }
    // The launcher, the file list and the pack must name the same programs.
    let list = done(fs::read_to_string(Path::new(REPO).join("npm/files.txt")));
    let listed: BTreeSet<&str> = list
        .lines()
        .filter_map(|line| line.split_once(" bin/")?.1.strip_suffix("/hall"))
        .collect();
    let launched: BTreeSet<&str> = SYSTEMS.iter().map(|&(_, _, folder)| folder).collect();
    assert_eq!(listed, launched);
}

#[test]
fn the_program_gets_the_arguments_the_process_the_exit_code_and_the_environment() {
    let package = Package::new();
    let mut command = package.command(&package.launcher());
    command
        .args(["ask", "two words", "", "--", "-n", "*", "$HOME 'x'"])
        .env("CDPATH", "/somewhere");
    let run = Runner::new(&mut command, &package.home.dir());
    let pid = run.process.0.id();
    let (exit, shown) = run.end();
    assert_eq!(exit, Some(7), "{shown}");
    assert_eq!(
        shown,
        format!(
            "{}pid {pid}\nCDPATH [/somewhere]\narg [ask]\narg [two words]\narg []\narg [--]\n\
             arg [-n]\narg [*]\narg [$HOME 'x']\n",
            package.reached("linux-x64")
        )
    );
}

#[test]
fn a_chain_of_links_leads_to_the_package() {
    let package = Package::new();
    let dir = package.home.dir();
    let links = folder(dir.join("my links"));
    let more = folder(dir.join("more"));
    // A relative link, an absolute link to it, and a relative link to that one.
    done(symlink("../a folder/pack/bin/hall", links.join("hall")));
    done(symlink(links.join("hall"), more.join("hall")));
    done(symlink("more/hall", dir.join("hall")));
    for launcher in [links.join("hall"), more.join("hall"), dir.join("hall")] {
        let (exit, shown) = package.run(&mut package.command(&launcher));
        assert_eq!(exit, Some(7), "{shown}");
        assert!(shown.starts_with(&package.reached("linux-x64")), "{shown}");
    }
}

#[test]
fn a_set_cdpath_does_not_move_the_launcher() {
    let package = Package::new();
    let dir = package.home.dir();
    let decoy = folder(dir.join("decoy"));
    folder(decoy.join("a folder/pack/bin"));
    // A relative path, which `cd` also looks for below CDPATH.
    let mut command = package.command(Path::new("a folder/pack/bin/hall"));
    command.env("CDPATH", &decoy);
    let (exit, shown) = package.run(&mut command);
    assert_eq!(exit, Some(7), "{shown}");
    assert!(shown.starts_with(&package.reached("linux-x64")), "{shown}");
}

#[test]
fn the_launcher_follows_40_links_and_no_more() {
    let package = Package::new();
    let dir = package.home.dir();
    // The system can refuse a long chain before the launcher runs, so a stand-in `readlink`
    // names one link again and again.
    done(symlink(STAND_IN, package.tools.join("readlink")));
    let link = dir.join("hall");
    done(symlink(package.launcher(), &link));
    let hops = dir.join("hops");
    let follow = |count: &str| {
        done(fs::write(&hops, count));
        package.run(
            package
                .command(&link)
                .env("HOPS", &hops)
                .env("BEHIND", package.launcher()),
        )
    };

    let (exit, shown) = follow("40\n");
    assert_eq!(exit, Some(7), "{shown}");
    assert!(shown.starts_with(&package.reached("linux-x64")), "{shown}");
    for count in ["41\n", "1000\n"] {
        assert_eq!(
            follow(count),
            (
                Some(1),
                "hall: more than 40 links lead to hall. Install it again: \
                 npm install -g @dean0x/townhall\n"
                    .to_owned()
            )
        );
    }
}

#[test]
fn an_unknown_system_gets_one_line() {
    let package = Package::new();
    for (system, machine) in [
        ("FreeBSD", "amd64"),
        ("Linux", "armv7l"),
        ("Darwin", "i386"),
    ] {
        let mut command = package.command(&package.launcher());
        command.env("SYSTEM", system).env("MACHINE", machine);
        assert_eq!(
            package.run(&mut command),
            (
                Some(1),
                format!(
                    "hall: no program for this system ({system} {machine}). Build hall from its \
                     source: https://github.com/dean0x/townhall\n"
                )
            )
        );
    }
}
