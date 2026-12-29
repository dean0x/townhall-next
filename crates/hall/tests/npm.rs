//! The launcher of the npm package, with stand-ins for the four programs.

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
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

/// A copy of the files that `scripts/pack.sh` reads, with a stand-in for each program.
fn source_tree(home: &Home) -> PathBuf {
    let tree = home.dir().join("tree");
    if tree.exists() {
        done(fs::remove_dir_all(&tree));
    }
    for file in [
        "Cargo.toml",
        "LICENSE",
        "README.md",
        "npm/bin/hall",
        "npm/files.txt",
        "npm/package.json",
        "scripts/pack.sh",
    ] {
        let copy = tree.join(file);
        folder(copy.parent().map(Path::to_path_buf).unwrap_or_default());
        done(fs::copy(Path::new(REPO).join(file), copy));
    }
    for (_, _, system) in SYSTEMS {
        done(fs::write(
            folder(tree.join("programs").join(system)).join("hall"),
            "program",
        ));
    }
    folder(tree.join("out"));
    tree
}

fn replace(file: PathBuf, from: &str, to: &str) {
    let text = done(fs::read_to_string(&file));
    assert!(text.contains(from), "{from}");
    done(fs::write(file, text.replacen(from, to, 1)));
}

/// The pack of this tree with the real `npm`, which gets no file outside the home of the test.
fn pack(home: &Home, tree: &Path) -> (Option<i32>, String) {
    let dir = home.dir();
    let mut command = Command::new("/bin/sh");
    command
        .args(["scripts/pack.sh", "programs", "out"])
        .env_clear()
        // A computer with no npm or jq fails this test at the first pack.
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &dir)
        .env("TMPDIR", folder(dir.join("tmp")))
        .env("npm_config_cache", dir.join("cache"))
        .current_dir(tree);
    Runner::new(&mut command, &dir).end()
}

fn packed(tree: &Path) -> Vec<String> {
    done(fs::read_dir(tree.join("out")))
        .map(|entry| done(entry).file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn the_pack_refuses_each_wrong_input_and_leaves_no_packed_file() {
    type Change = fn(&Path);
    let cases: [(Change, &str); 6] = [
        (
            |tree| done(fs::remove_file(tree.join("programs/linux-arm64/hall"))),
            "no program for linux-arm64: put it at programs/linux-arm64/hall",
        ),
        (
            |tree| {
                let extra = tree.join("npm/bin/extra");
                done(fs::write(&extra, ""));
                // The umask of the computer must not change the mode in the refusal.
                done(fs::set_permissions(
                    extra,
                    fs::Permissions::from_mode(0o644),
                ));
            },
            "the pack differs from npm/files.txt: expected 'no more', packed '0644 bin/extra'",
        ),
        (
            |tree| replace(tree.join("npm/files.txt"), "0755 bin/linux-x64/hall\n", ""),
            "the pack differs from npm/files.txt: expected 'no more', \
             packed '0755 bin/linux-x64/hall'",
        ),
        (
            |tree| {
                let scripts = "{\n  \"scripts\": { \"postinstall\": \"true\" },";
                replace(tree.join("npm/package.json"), "{", scripts);
            },
            "npm/package.json must have no script and no dependency",
        ),
        (
            |tree| {
                let dependency = "{\n  \"dependencies\": { \"left-pad\": \"1.3.0\" },";
                replace(tree.join("npm/package.json"), "{", dependency);
            },
            "npm/package.json must have no script and no dependency",
        ),
        (
            |tree| replace(tree.join("Cargo.toml"), "\nversion = ", "\nrelease = "),
            "no version in [workspace.package] of Cargo.toml",
        ),
    ];
    let home = Home::new();

    // The tree with no change packs, so each refusal below comes from its own change.
    let tree = source_tree(&home);
    let (exit, shown) = pack(&home, &tree);
    assert_eq!(exit, Some(0), "{shown}");
    assert_eq!(packed(&tree).len(), 1, "{shown}");

    for (change, refusal) in cases {
        let tree = source_tree(&home);
        change(&tree);
        assert_eq!(
            pack(&home, &tree),
            (Some(1), format!("pack.sh: {refusal}\n"))
        );
        assert_eq!(packed(&tree), Vec::<String>::new(), "{refusal}");
    }
}

#[test]
fn the_pack_reads_the_list_of_npm_10_11_and_12() {
    let home = Home::new();
    let tools = folder(home.dir().join("tools"));
    done(symlink(STAND_IN, tools.join("npm")));
    let list = done(fs::read_to_string(Path::new(REPO).join("npm/files.txt")));
    let files: Vec<String> = list
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(mode, name)| {
            let mode = u32::from_str_radix(mode, 8).unwrap_or_else(|error| panic!("{error}"));
            format!(r#"{{"path":"{name}","mode":{mode}}}"#)
        })
        .collect();
    let package = format!(
        r#"{{"filename":"dean0x-townhall-0.0.0.tgz","files":[{}]}}"#,
        files.join(",")
    );
    // npm 10 and 11 give an array, npm 12 an object with the name of the package as the key.
    for (before, after) in [("[", "]"), (r#"{"@dean0x/townhall":"#, "}")] {
        let form = format!("{before}{package}{after}");
        for (json, exit) in [
            (form.clone(), 0),
            (form.replacen(r#""mode":493"#, r#""mode":420"#, 1), 1),
        ] {
            let tree = source_tree(&home);
            let answer = home.dir().join("packed.json");
            done(fs::write(&answer, json));
            let mut command = Command::new("/bin/sh");
            command
                .args(["scripts/pack.sh", "programs", "out"])
                .env_clear()
                .env(
                    "PATH",
                    format!(
                        "{}:{}",
                        tools.display(),
                        std::env::var_os("PATH").unwrap_or_default().display()
                    ),
                )
                .env("TMPDIR", folder(home.dir().join("tmp")))
                .env("PACKED", &answer)
                .current_dir(&tree);
            let (code, shown) = Runner::new(&mut command, &home.dir()).end();
            assert_eq!(code, Some(exit), "{before}: {shown}");
            assert_eq!(packed(&tree).len(), usize::from(exit == 0), "{shown}");
        }
    }
}
