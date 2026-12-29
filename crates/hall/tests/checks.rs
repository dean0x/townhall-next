//! The scripts that the workflows run: what each check refuses.

mod support;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use support::{Home, Runner};

const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

const CI: &str = ".github/workflows/ci.yml";
const CHECKOUT: &str = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1";

fn done<T>(result: std::io::Result<T>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

/// The files of one folder of the repository whose name has this ending.
fn listed(folder: &str, ending: &str) -> Vec<String> {
    done(fs::read_dir(Path::new(REPO).join(folder)))
        .filter_map(|entry| done(entry).file_name().into_string().ok())
        .filter(|name| name.ends_with(ending))
        .map(|name| format!("{folder}/{name}"))
        .collect()
}

/// A new git repository with a copy of each file that the check reads.
fn copy(home: &Home) -> PathBuf {
    let tree = home.dir().join("tree");
    if tree.exists() {
        done(fs::remove_dir_all(&tree));
    }
    let mut files: Vec<String> = [
        ".gitignore",
        "CLAUDE.md",
        "README.md",
        "SECURITY.md",
        "npm/bin/hall",
        "npm/package.json",
        "scripts/check-workflows.sh",
    ]
    .map(str::to_owned)
    .into();
    files.extend(listed(".github/workflows", ".yml"));
    files.extend(listed("docs", ".md"));
    for file in files {
        let copy = tree.join(&file);
        done(fs::create_dir_all(
            copy.parent().unwrap_or_else(|| panic!("{file}")),
        ));
        done(fs::copy(Path::new(REPO).join(&file), copy));
    }
    let mut git = Command::new("git");
    git.args(["init", "--quiet"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home.dir())
        .current_dir(&tree);
    let (exit, shown) = Runner::new(&mut git, &home.dir()).end();
    assert_eq!(exit, Some(0), "{shown}");
    tree
}

fn check(home: &Home, tree: &Path) -> (Option<i32>, String) {
    let mut command = Command::new("/bin/sh");
    command
        .arg("scripts/check-workflows.sh")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home.dir())
        .current_dir(tree);
    Runner::new(&mut command, &home.dir()).end()
}

/// Put `to` in the place of the first `from`. With no `from`, add `to` at the end.
fn change(file: &Path, from: &str, to: &str) {
    let text = done(fs::read_to_string(file));
    assert!(text.contains(from), "{from}");
    let changed = if from.is_empty() {
        text + to
    } else {
        text.replacen(from, to, 1)
    };
    done(fs::write(file, changed));
}

#[test]
fn the_workflow_check_refuses_each_broken_rule() {
    const ACTION: &str = "an action needs a full commit SHA and its version";
    const RIGHTS: &str = "the top of a workflow gives read rights only";
    const SCRIPT: &str = "an expression is in a script, so pass it through env";
    const TOKEN: &str = "a long-lived token or a secret";
    const ADDRESS: &str = "an address of the build repository";
    const INSTALL: &str = "an install line with another name";
    // Made here, so no file of the repository holds text of the form of a token.
    let literal = format!("# ghp_{}\n", "a1".repeat(18));
    let cases: [(&str, &str, &str, &str); 18] = [
        (CI, CHECKOUT, "actions/checkout@v7", ACTION),
        (CI, CHECKOUT, "actions/checkout@3d3c42e # v7.0.1", ACTION),
        (
            CI,
            CHECKOUT,
            "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
            ACTION,
        ),
        (CI, "  contents: read", "  contents: write", RIGHTS),
        (
            CI,
            "permissions:\n  contents: read",
            "permissions: write-all",
            RIGHTS,
        ),
        (CI, "permissions:\n  contents: read", "", RIGHTS),
        (
            CI,
            "",
            "      - run: echo \"${{ github.event.pull_request.title }}\"\n",
            SCRIPT,
        ),
        (
            CI,
            "",
            "      - name: x\n        run: |\n          true\n\n          echo ${{ github.head_ref }}\n",
            SCRIPT,
        ),
        (
            CI,
            "",
            "      - {name: x, run: \"echo ${{ github.head_ref }}\"}\n",
            SCRIPT,
        ),
        (
            CI,
            "",
            "        env:\n          A: ${{ secrets.NPM }}\n",
            TOKEN,
        ),
        (CI, "", "    secrets: inherit\n", TOKEN),
        (CI, "", &literal, TOKEN),
        (
            "README.md",
            "",
            "See https://github.com/dean0x/townhall-next.\n",
            ADDRESS,
        ),
        ("docs/guide.md", "", "npm install -g townhall\n", INSTALL),
        ("README.md", "", "Run `npx hall ask`.\n", INSTALL),
        ("README.md", "", "brew install hall\n", INSTALL),
        (".gitignore", "\n.env*\n", "\n", "git does not ignore .env"),
        (
            "SECURITY.md",
            "",
            "The direct link to the form is https://github.com/dean0x/townhall-next/security/advisories/new.\n",
            ADDRESS,
        ),
    ];
    let home = Home::new();
    assert_eq!(check(&home, &copy(&home)), (Some(0), String::new()));
    for (file, from, to, fault) in cases {
        let tree = copy(&home);
        change(&tree.join(file), from, to);
        let (exit, shown) = check(&home, &tree);
        assert_eq!(exit, Some(1), "{fault}: {to}: {shown}");
        let first = shown.lines().next().unwrap_or_default();
        assert!(
            first.starts_with(&format!("check-workflows.sh: {fault}")),
            "{to}: {shown}"
        );
    }
}

#[test]
fn the_workflow_check_needs_the_ignored_folder_of_local_data() {
    let home = Home::new();
    let tree = copy(&home);
    let ignore = tree.join(".gitignore");
    // The name of the folder is in `.gitignore` only.
    let text = done(fs::read_to_string(&ignore));
    let line = text
        .lines()
        .find(|line| line.starts_with('.') && line.ends_with('/'))
        .unwrap_or_else(|| panic!("{text}"));
    change(&ignore, &format!("\n{line}\n"), "\n");
    assert_eq!(
        check(&home, &tree),
        (
            Some(1),
            "check-workflows.sh: no line of .gitignore names the folder of local tool data\n"
                .to_owned()
        )
    );
}

#[test]
fn the_install_check_refuses_another_package_before_it_starts() {
    const USE: &str = "check-install.sh: use: scripts/check-install.sh <packed file, or \
                       @dean0x/townhall@VERSION>\n";
    let home = Home::new();
    // With no npm in the path, a script that goes on by a fault can install nothing.
    let tools = home.dir().join("tools");
    done(fs::create_dir(&tools));
    for tool in ["basename", "dirname", "grep"] {
        done(symlink(format!("/usr/bin/{tool}"), tools.join(tool)));
    }
    let run = |arguments: &[&str]| {
        let mut command = Command::new("/bin/sh");
        command
            .arg(Path::new(REPO).join("scripts/check-install.sh"))
            .args(arguments)
            .env_clear()
            .env("PATH", &tools)
            .current_dir(home.dir());
        Runner::new(&mut command, &home.dir()).end()
    };
    for arguments in [
        &[][..],
        &["townhall@1.0.0"],
        &["@dean0x/townhall"],
        &["@dean0x/townhall@latest"],
        &["@dean0x/townhall@1.0.0 --foreground-scripts"],
        &["@dean0x/townhall@1.0.0\n@other/name@1.0.0"],
        &["@dean0x/townhall@1.0.0", "more"],
    ] {
        assert_eq!(run(arguments), (Some(1), USE.to_owned()), "{arguments:?}");
    }
    assert_eq!(
        run(&["gone.tgz"]),
        (
            Some(1),
            "check-install.sh: no such packed file: gone.tgz\n".to_owned()
        )
    );
}

#[test]
fn the_workflow_check_refuses_the_other_ending_of_a_workflow() {
    let home = Home::new();
    let tree = copy(&home);
    done(fs::write(
        tree.join(".github/workflows/other.yaml"),
        "on: push\npermissions: write-all\n",
    ));
    assert_eq!(
        check(&home, &tree),
        (
            Some(1),
            "check-workflows.sh: a workflow ends in .yml, so rename it: \
             .github/workflows/other.yaml\n"
                .to_owned()
        )
    );
}

const STAND_IN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/release-stand-in.sh"
);
/// The files that the build sums, for the version 1.2.3.
const SUMMED: [&str; 5] = [
    "dean0x-townhall-1.2.3.tgz",
    "hall-1.2.3-aarch64-apple-darwin.tar.gz",
    "hall-1.2.3-aarch64-unknown-linux-musl.tar.gz",
    "hall-1.2.3-x86_64-apple-darwin.tar.gz",
    "hall-1.2.3-x86_64-unknown-linux-musl.tar.gz",
];
/// The sum that npm gives for a packed file with the text `package` and a newline.
const INTEGRITY: &str = "\"sha512-XqIs1KSd4TvrhsIQpy8sJJE+YUi+Ebks9BhxQOQatw6g2/zQRfibNjE1sTdY1x4D\
                         SPox9RQGGTW1dLfnRJMnsg==\"";

/// A commit of `main` with the release script, and stand-ins for the tools that leave the
/// computer.
struct Release {
    home: Home,
    tree: PathBuf,
    state: PathBuf,
    tools: PathBuf,
    commit: String,
    sums: String,
}

impl Release {
    fn new(version: &str) -> Self {
        let home = Home::new();
        let [tree, state, tools] = ["tree", "state of the tools", "tools"].map(|name| {
            let folder = home.dir().join(name);
            done(fs::create_dir(&folder));
            folder
        });
        done(fs::create_dir(tree.join("scripts")));
        done(fs::copy(
            Path::new(REPO).join("scripts/check-release.sh"),
            tree.join("scripts/check-release.sh"),
        ));
        done(fs::write(
            tree.join("Cargo.toml"),
            format!("[workspace.package]\nversion = \"{version}\"\n"),
        ));
        for tool in ["gh", "npm", "sleep"] {
            done(symlink(STAND_IN, tools.join(tool)));
        }
        let mut release = Self {
            home,
            tree,
            state,
            tools,
            commit: String::new(),
            sums: String::new(),
        };
        release.git(&["init", "--quiet"]);
        release.git(&["add", "."]);
        release.git(&["commit", "--quiet", "--message", "first"]);
        release.commit = release.git(&["rev-parse", "HEAD"]);
        release.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        release
    }

    fn git(&self, arguments: &[&str]) -> String {
        let mut command = Command::new("git");
        command
            .args(arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.home.dir())
            .env("GIT_AUTHOR_NAME", "A Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
            .env("GIT_COMMITTER_NAME", "A Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
            .current_dir(&self.tree);
        let (exit, shown) = Runner::new(&mut command, &self.home.dir()).end();
        assert_eq!(exit, Some(0), "{arguments:?}: {shown}");
        shown.trim_end().to_owned()
    }

    /// The script in a run of the pushed tag v1.2.3, with `change` over that environment.
    fn run(&self, arguments: &[&str], change: &[(&str, &str)]) -> (Option<i32>, String) {
        let mut command = Command::new("/bin/sh");
        command
            .arg(self.tree.join("scripts/check-release.sh"))
            .args(arguments)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.tools.to_string_lossy()),
            )
            .env("HOME", self.home.dir())
            .env("STATE", &self.state)
            .env("GITHUB_EVENT_NAME", "push")
            .env("GITHUB_REPOSITORY", "dean0x/townhall")
            .env("GITHUB_REF", "refs/tags/v1.2.3")
            .env("GITHUB_SHA", &self.commit)
            .env("SUMS", &self.sums)
            .envs(change.iter().copied())
            .current_dir(self.home.dir());
        Runner::new(&mut command, &self.home.dir()).end()
    }

    /// The answer of a tool. `None` makes the tool fail.
    fn set(&self, answer: &str, text: Option<&str>) {
        let file = self.state.join(answer);
        match text {
            Some(text) => done(fs::write(file, text)),
            None => {
                if file.exists() {
                    done(fs::remove_file(file));
                }
            }
        }
    }

    fn calls(&self) -> Vec<String> {
        let calls = self.state.join("calls");
        if !calls.exists() {
            return Vec::new();
        }
        let text = done(fs::read_to_string(&calls));
        done(fs::remove_file(calls));
        text.lines().map(str::to_owned).collect()
    }

    /// The files and the sums as the build makes them, and answers of the tools for a first
    /// release.
    fn built(&mut self) -> PathBuf {
        let folder = self.home.dir().join("release");
        if folder.exists() {
            done(fs::remove_dir_all(&folder));
        }
        done(fs::create_dir(&folder));
        for name in SUMMED {
            let text = if name.ends_with(".tgz") {
                "package\n".to_owned()
            } else {
                format!("{name}\n")
            };
            done(fs::write(folder.join(name), text));
        }
        self.sums = self.sum(&folder);
        done(fs::write(
            folder.join("SHA256SUMS"),
            format!("{}\n", self.sums),
        ));
        self.set("tag", Some(&format!("{{\"sha\":\"{}\"}}", self.commit)));
        self.set("attested", Some(""));
        self.set("releases", Some("[]"));
        self.set("created", Some(""));
        self.set("versions", Some("[\"0.3.0\"]"));
        self.set("published", Some(""));
        folder
    }

    fn sum(&self, folder: &Path) -> String {
        let mut command = Command::new("/usr/bin/shasum");
        command
            .args(["-a", "256"])
            .args(SUMMED)
            .env_clear()
            .current_dir(folder);
        let (exit, shown) = Runner::new(&mut command, &self.home.dir()).end();
        assert_eq!(exit, Some(0), "{shown}");
        shown.trim_end().to_owned()
    }
}

/// The run ended with a fault, and its last line starts with this text.
#[track_caller]
fn refused((exit, shown): (Option<i32>, String), fault: &str) {
    assert_eq!(exit, Some(1), "{fault}: {shown}");
    let last = shown.lines().last().unwrap_or_default();
    assert!(
        last.starts_with(&format!("check-release.sh: {fault}")),
        "{fault}: {shown}"
    );
}

/// One run of `ci` as GitHub lists it.
fn run_of_ci(commit: &str, branch: &str, event: &str, status: &str, conclusion: &str) -> String {
    format!(
        "{{\"head_sha\":\"{commit}\",\"head_branch\":\"{branch}\",\"event\":\"{event}\",\
         \"status\":\"{status}\",\"conclusion\":{conclusion}}}"
    )
}

fn runs(listed: &[String]) -> String {
    format!("{{\"workflow_runs\":[{}]}}", listed.join(","))
}

fn green(commit: &str) -> String {
    run_of_ci(commit, "main", "push", "completed", "\"success\"")
}

#[test]
fn the_release_guard_accepts_only_a_tag_of_this_version_in_this_repository() {
    const FORM: &str = "a release needs a tag of the form vX.Y.Z";
    let release = Release::new("1.2.3");
    release.set("runs", Some(&runs(&[green(&release.commit)])));
    assert_eq!(
        release.run(&["guard"], &[]),
        (Some(0), "1.2.3\n".to_owned())
    );
    assert_eq!(
        release.calls(),
        [format!(
            "gh api repos/dean0x/townhall/actions/workflows/ci.yml/runs?head_sha={}&branch=main\
             &event=push&per_page=100",
            release.commit
        )]
    );
    let other = "a".repeat(40);
    for (name, value, fault) in [
        ("GITHUB_REF", "refs/tags/v1.2", FORM),
        ("GITHUB_REF", "refs/tags/v1.2.3-rc.1", FORM),
        ("GITHUB_REF", "refs/tags/v01.2.3", FORM),
        ("GITHUB_REF", "refs/heads/v1.2.3", FORM),
        ("GITHUB_REF", "refs/tags/v1.2.3\nrefs/tags/v1.2.3", FORM),
        (
            "GITHUB_REF",
            "refs/tags/v1.2.4",
            "the tag is v1.2.4, and Cargo.toml has version 1.2.3",
        ),
        (
            "GITHUB_REPOSITORY",
            "dean0x/other",
            "releases are made in dean0x/townhall only",
        ),
        ("GITHUB_REPOSITORY", "", "GITHUB_REPOSITORY names no"),
        ("GITHUB_SHA", "main", "GITHUB_SHA names no commit"),
        ("GITHUB_SHA", &other, "the checkout is not the commit"),
        ("GITHUB_EVENT_NAME", "schedule", "only a pushed tag and"),
    ] {
        refused(release.run(&["guard"], &[(name, value)]), fault);
        assert_eq!(release.calls(), [""; 0], "{value}");
    }
}

#[test]
fn the_release_guard_needs_a_commit_of_main_and_its_green_ci() {
    const NONE: &str = "no run of ci for this commit on main";
    const NOT_GREEN: &str = "ci of this commit on main is not green";
    const UNKNOWN: &str = "gh gave an answer that is not a list of runs";
    let mut release = Release::new("1.2.3");
    let commit = release.commit.clone();
    let other = "a".repeat(40);
    let red = run_of_ci(&commit, "main", "push", "completed", "\"failure\"");
    for (answer, fault) in [
        (Some(runs(&[])), NONE),
        (Some(runs(&[green(&other)])), NONE),
        (
            Some(runs(&[run_of_ci(
                &commit,
                "topic",
                "push",
                "completed",
                "\"success\"",
            )])),
            NONE,
        ),
        (
            Some(runs(&[run_of_ci(
                &commit,
                "main",
                "pull_request",
                "completed",
                "\"success\"",
            )])),
            NONE,
        ),
        (Some(runs(std::slice::from_ref(&red))), NOT_GREEN),
        (Some(runs(&[green(&commit), red])), NOT_GREEN),
        (
            Some(runs(&[run_of_ci(
                &commit,
                "main",
                "push",
                "in_progress",
                "null",
            )])),
            NOT_GREEN,
        ),
        (None, "gh could not list the runs of ci"),
        (Some(String::new()), UNKNOWN),
        (Some("{\"message\":\"Not Found\"}".to_owned()), UNKNOWN),
        (Some("{\"workflow_runs\":{}}".to_owned()), UNKNOWN),
        (Some(runs(&[green(&commit)]).repeat(2)), UNKNOWN),
    ] {
        release.set("runs", answer.as_deref());
        refused(release.run(&["guard"], &[]), fault);
    }

    release.git(&[
        "commit",
        "--quiet",
        "--allow-empty",
        "--message",
        "not merged",
    ]);
    release.commit = release.git(&["rev-parse", "HEAD"]);
    release.set("runs", Some(&runs(&[green(&release.commit)])));
    refused(release.run(&["guard"], &[]), "not a commit of main");
    release.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    refused(
        release.run(&["guard"], &[]),
        "git could not compare this commit with main",
    );
}

#[test]
fn a_run_by_hand_checks_what_needs_no_tag_and_says_what_it_leaves() {
    let release = Release::new("0.4.0-rc.1");
    let by_hand = [
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REPOSITORY", "dean0x/other"),
        ("GITHUB_REF", "refs/heads/main"),
    ];
    release.set("runs", Some(&runs(&[green(&release.commit)])));
    assert_eq!(
        release.run(&["guard"], &by_hand),
        (
            Some(0),
            "check-release.sh: a run by hand, so not checked: the repository, the tag, the \
             attestation, the GitHub release and the version on npm. Nothing is published.\n\
             0.4.0-rc.1\n"
                .to_owned()
        )
    );
    release.set("runs", Some(&runs(&[])));
    refused(
        release.run(&["guard"], &by_hand),
        "no run of ci for this commit on main",
    );
    refused(
        release.run(&["guard"], &[("GITHUB_REF", "refs/tags/v0.4.0")]),
        "the tag is v0.4.0, and Cargo.toml has version 0.4.0-rc.1",
    );
}

/// The answer of GitHub for an environment with these protection rules.
fn environment(rules: &str) -> String {
    format!("{{\"name\":\"release\",\"protection_rules\":[{rules}]}}")
}

#[test]
fn a_release_needs_an_environment_with_a_required_reviewer() {
    const NONE: &str = "the environment release has no required reviewer: add one in Settings";
    const ODD: &str = "gh gave an answer that is not an environment: check the environment release";
    const FAILED: &str = "gh could not read the environment release: if it is absent, make it";
    const BRANCHES: &str = "{\"type\":\"branch_policy\"}";
    let reviewed = environment(&format!(
        "{BRANCHES},{{\"type\":\"required_reviewers\",\"reviewers\":[{{\"type\":\"User\"}}]}}"
    ));
    let release = Release::new("1.2.3");
    release.set("environment", Some(&reviewed));
    assert_eq!(release.run(&["approval"], &[]), (Some(0), String::new()));
    assert_eq!(
        release.calls(),
        ["gh api repos/dean0x/townhall/environments/release"]
    );

    let no_reviewer = [
        environment(""),
        environment(BRANCHES),
        environment("{\"type\":\"required_reviewers\",\"reviewers\":[]}"),
    ];
    let bad = [
        String::new(),
        "not json".to_owned(),
        format!("{reviewed} {{}}"),
        "[]".to_owned(),
        "{\"name\":\"release\"}".to_owned(),
        "{\"protection_rules\":{}}".to_owned(),
        environment("{}"),
        environment("{\"type\":\"required_reviewers\"}"),
        environment("{\"type\":\"required_reviewers\",\"reviewers\":true}"),
    ];
    for (answers, fault) in [(&no_reviewer[..], NONE), (&bad[..], ODD)] {
        for answer in answers {
            release.set("environment", Some(answer));
            refused(release.run(&["approval"], &[]), fault);
        }
    }

    // A call that fails stops the run, with no text and with a text that would pass.
    for answer in [None, Some(reviewed.as_str())] {
        release.set("environment", answer);
        release.set("refused", Some(""));
        refused(release.run(&["approval"], &[]), FAILED);
    }
    // No environment: GitHub answers 404.
    release.set(
        "environment",
        Some("{\"message\":\"Not Found\",\"status\":\"404\"}"),
    );
    refused(release.run(&["approval"], &[]), FAILED);

    let workflow = done(fs::read_to_string(Path::new(REPO).join(RELEASE)));
    let step = "        run: scripts/check-release.sh approval";
    assert!(job(&workflow, "guard").iter().any(|line| line == step));
}

#[test]
fn a_changed_missing_or_extra_release_file_stops_each_job() {
    const CHANGED: &str = "hall-1.2.3-x86_64-apple-darwin.tar.gz changed after the build";
    const SUMS: &str = "SHA256SUMS is not the sums of the build";
    const LIST: &str = "the folder does not hold exactly the release files of 1.2.3";
    const PLAIN: &str = "not a plain file: hall-1.2.3-x86_64-apple-darwin.tar.gz";
    let mut release = Release::new("1.2.3");
    for part in ["files", "release", "publish"] {
        for (change, fault) in [
            ("file", CHANGED),
            ("file and its line", SUMS),
            ("extra", LIST),
            ("missing", LIST),
            ("link", PLAIN),
            ("no sums", "SUMS is empty"),
            ("a line more", "the sums of the build are not 5 lines"),
        ] {
            let folder = release.built();
            let file = folder.join(SUMMED[3]);
            let mut environment = Vec::new();
            match change {
                "file" => done(fs::write(&file, "other\n")),
                "file and its line" => {
                    done(fs::write(&file, "other\n"));
                    let sums = format!("{}\n", release.sum(&folder));
                    done(fs::write(folder.join("SHA256SUMS"), sums));
                }
                "extra" => done(fs::write(folder.join(".extra"), "")),
                "missing" => done(fs::remove_file(&file)),
                "link" => {
                    let aside = release.home.dir().join("aside");
                    done(fs::rename(&file, &aside));
                    done(symlink(aside, &file));
                }
                "a line more" => {
                    release.sums = format!("{}\n{}  other", release.sums, "0".repeat(64));
                    let sums = format!("{}\n", release.sums);
                    done(fs::write(folder.join("SHA256SUMS"), sums));
                }
                _ => environment.push(("SUMS", "")),
            }
            let folder = folder.to_string_lossy().into_owned();
            refused(release.run(&[part, &folder, "1.2.3"], &environment), fault);
            assert_eq!(release.calls(), [""; 0], "{part}: {change}");
        }
        let folder = release.built().to_string_lossy().into_owned();
        let (exit, shown) = release.run(&[part, &folder, "1.2.3"], &[]);
        assert_eq!(exit, Some(0), "{part}: {shown}");
        release.calls();
    }
}

#[test]
fn a_write_needs_the_pushed_tag_its_commit_and_an_attestation() {
    const ONLY: &str = "only the pushed tag v1.2.3 in dean0x/townhall may write";
    let mut release = Release::new("1.2.3");
    let folder = release.built().to_string_lossy().into_owned();
    for part in ["release", "publish"] {
        let arguments = [part, &folder, "1.2.3"];
        for (name, value) in [
            ("GITHUB_EVENT_NAME", "workflow_dispatch"),
            ("GITHUB_REPOSITORY", "dean0x/other"),
            ("GITHUB_REF", "refs/heads/main"),
        ] {
            refused(release.run(&arguments, &[(name, value)]), ONLY);
            assert_eq!(release.calls(), [""; 0], "{part}: {value}");
        }
        refused(
            release.run(&[part, &folder, "1.2.3-rc.1"], &[]),
            "a release has a version of the form X.Y.Z, not 1.2.3-rc.1",
        );
        for (tag, fault) in [
            (
                Some(format!("{{\"sha\":\"{}\"}}", "a".repeat(40))),
                "the tag v1.2.3 does not name the commit of this run",
            ),
            (
                Some("{}".to_owned()),
                "gh gave an answer that is not a commit",
            ),
            (None, "gh could not read the tag v1.2.3"),
        ] {
            release.set("tag", tag.as_deref());
            refused(release.run(&arguments, &[]), fault);
            assert_eq!(release.calls().len(), 1, "{part}: {fault}");
        }
        release.built();
        release.set("attested", None);
        refused(
            release.run(&arguments, &[]),
            "no attestation of this release for dean0x-townhall-1.2.3.tgz",
        );
        assert_eq!(release.calls().len(), 2, "{part}");
        release.built();
    }
    let (exit, shown) = release.run(&["release", &folder, "1.2.3"], &[]);
    assert_eq!(exit, Some(0), "{shown}");
    let calls = release.calls();
    // The tag, one check for each summed file, the list of releases and the new release. A line
    // that starts no call is the second line of the notes.
    let count = calls.iter().filter(|call| call.starts_with("gh ")).count();
    assert_eq!(count, 8, "{calls:?}");
    assert_eq!(
        calls[1],
        format!(
            "gh attestation verify {folder}/dean0x-townhall-1.2.3.tgz --repo dean0x/townhall \
             --signer-workflow dean0x/townhall/.github/workflows/release.yml --source-ref \
             refs/tags/v1.2.3 --source-digest {} --deny-self-hosted-runners",
            release.commit
        )
    );
}

/// The list of releases with one release of v1.2.3 that has these files.
fn listed_release(draft: bool, files: &[&str]) -> String {
    let assets: Vec<String> = files
        .iter()
        .map(|name| format!("{{\"name\":\"{name}\"}}"))
        .collect();
    format!(
        "[{{\"tag_name\":\"v0.9.0\",\"draft\":false,\"assets\":[]}},\
         {{\"tag_name\":\"v1.2.3\",\"draft\":{draft},\"assets\":[{}]}}]",
        assets.join(",")
    )
}

#[test]
fn a_release_is_made_once_and_a_present_one_needs_equal_bytes() {
    const OTHER: &str = "the release v1.2.3 has other files or other bytes";
    const UNKNOWN: &str = "gh gave an answer that is not a list of releases";
    let mut release = Release::new("1.2.3");
    let folder = release.built().to_string_lossy().into_owned();
    let arguments = ["release", folder.as_str(), "1.2.3"];
    let made = |release: &Release| {
        release
            .calls()
            .iter()
            .filter(|call| call.starts_with("gh release create"))
            .cloned()
            .collect::<Vec<_>>()
    };

    let (exit, shown) = release.run(&arguments, &[]);
    assert_eq!(exit, Some(0), "{shown}");
    let calls = release.calls().join("\n");
    let files: Vec<String> = ["SHA256SUMS"]
        .iter()
        .chain(&SUMMED)
        .map(|name| format!("{folder}/{name}"))
        .collect();
    let create = format!(
        "gh release create v1.2.3 --repo dean0x/townhall --verify-tag --title v1.2.3 --notes \
         Install: npm install -g @dean0x/townhall@1.2.3\nCheck a file of this release: gh \
         attestation verify FILE -R dean0x/townhall {}",
        files.join(" ")
    );
    assert!(calls.ends_with(&create), "{calls}");

    let mut all = vec!["SHA256SUMS"];
    all.extend(SUMMED);
    let assets = release.state.join("asset");
    done(fs::create_dir(&assets));
    for name in &all {
        done(fs::copy(Path::new(&folder).join(name), assets.join(name)));
    }
    release.set("releases", Some(&listed_release(false, &all)));
    let (exit, shown) = release.run(&arguments, &[]);
    assert_eq!(exit, Some(0), "{shown}");
    assert_eq!(made(&release), [""; 0]);

    let mut more = all.clone();
    more.push("extra.txt");
    for (listed, fault) in [
        (Some(listed_release(false, &SUMMED)), OTHER),
        (Some(listed_release(false, &more)), OTHER),
        (
            Some(listed_release(true, &all)),
            "the release v1.2.3 is not published",
        ),
        (
            Some(format!(
                "[{},{}]",
                "{\"tag_name\":\"v1.2.3\"}", "{\"tag_name\":\"v1.2.3\"}"
            )),
            "there are 2 releases of v1.2.3",
        ),
        (None, "gh could not list the releases"),
        (Some(String::new()), UNKNOWN),
        (Some("{\"message\":\"Not Found\"}".to_owned()), UNKNOWN),
        (Some("[{}]".to_owned()), UNKNOWN),
    ] {
        release.set("releases", listed.as_deref());
        refused(release.run(&arguments, &[]), fault);
        assert_eq!(made(&release), [""; 0], "{fault}");
    }

    release.set("releases", Some(&listed_release(false, &all)));
    done(fs::write(assets.join(SUMMED[1]), "other\n"));
    refused(release.run(&arguments, &[]), OTHER);
    assert_eq!(made(&release), [""; 0]);
    done(fs::remove_dir_all(&assets));
    refused(
        release.run(&arguments, &[]),
        "gh could not download the release v1.2.3",
    );
    assert_eq!(made(&release), [""; 0]);

    release.set("releases", Some("[]"));
    release.set("created", None);
    refused(
        release.run(&arguments, &[]),
        "gh could not make the release",
    );
}

#[test]
fn a_version_is_published_once_and_a_present_one_needs_equal_bytes() {
    const VERSIONS: &str = "npm gave an answer that is not a list of versions";
    const SUM: &str = "npm gave an answer that is not a sha512 sum";
    let mut release = Release::new("1.2.3");
    let folder = release.built().to_string_lossy().into_owned();
    let arguments = ["publish", folder.as_str(), "1.2.3"];
    let published = |release: &Release| {
        release
            .calls()
            .iter()
            .filter(|call| call.starts_with("npm publish"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let publish = format!("npm publish {folder}/dean0x-townhall-1.2.3.tgz --access public");

    // A package with one version can give a text in the place of a list.
    for versions in ["[\"0.3.0\",\"1.2.30\"]", "\"0.3.0\""] {
        release.set("versions", Some(versions));
        let (exit, shown) = release.run(&arguments, &[]);
        assert_eq!(exit, Some(0), "{versions}: {shown}");
        assert_eq!(published(&release), [publish.as_str()], "{versions}");
    }

    release.set("integrity", Some(INTEGRITY));
    for versions in ["[\"0.3.0\",\"1.2.3\"]", "\"1.2.3\""] {
        release.set("versions", Some(versions));
        let (exit, shown) = release.run(&arguments, &[]);
        assert_eq!(exit, Some(0), "{versions}: {shown}");
        assert_eq!(published(&release), [""; 0], "{versions}");
    }

    for (integrity, fault) in [
        (
            Some("\"sha512-AAAA\""),
            "npm has @dean0x/townhall@1.2.3 with other bytes",
        ),
        (None, "npm did not give the sum of @dean0x/townhall@1.2.3"),
        (Some(""), SUM),
        (Some("\"sha1-AAAA\""), SUM),
        (Some("{\"error\":{}}"), SUM),
    ] {
        release.set("integrity", integrity);
        refused(release.run(&arguments, &[]), fault);
        assert_eq!(published(&release), [""; 0], "{fault}");
    }

    for (versions, fault) in [
        (None, "npm did not list the versions of @dean0x/townhall"),
        (Some(""), VERSIONS),
        (Some("[]"), VERSIONS),
        (Some("{\"error\":{\"code\":\"E404\"}}"), VERSIONS),
    ] {
        release.set("versions", versions);
        refused(release.run(&arguments, &[]), fault);
        assert_eq!(published(&release), [""; 0], "{fault}");
    }

    release.set("versions", Some("[\"0.3.0\"]"));
    release.set("published", None);
    refused(release.run(&arguments, &[]), "npm publish failed");
}

#[test]
fn the_wait_for_npm_ends_when_the_version_shows_or_at_its_limit() {
    const PACKAGE: &str = "@dean0x/townhall@1.2.3";
    const LAST: &str = "npm does not show @dean0x/townhall@1.2.3 after 30 tries";
    let release = Release::new("1.2.3");
    let views = |release: &Release| {
        let calls = release.calls();
        let count = |start: &str| calls.iter().filter(|call| call.starts_with(start)).count();
        (count("npm view"), count("sleep 10"))
    };

    release.set("version", Some("\"1.2.3\""));
    release.set("later", Some("2"));
    let (exit, shown) = release.run(&["wait", PACKAGE], &[]);
    assert_eq!(exit, Some(0), "{shown}");
    assert_eq!(views(&release), (3, 2));

    // A registry that does not have the version can fail, or answer with nothing.
    release.set("later", None);
    for answer in [None, Some("")] {
        release.set("version", answer);
        refused(release.run(&["wait", PACKAGE], &[]), LAST);
        assert_eq!(views(&release), (30, 29), "{answer:?}");
    }

    release.set("version", Some("\"1.2.4\""));
    refused(
        release.run(&["wait", PACKAGE], &[]),
        "npm gave an answer that is not the version 1.2.3",
    );
    assert_eq!(views(&release), (1, 0));

    for package in ["@dean0x/townhall@latest", "townhall@1.2.3", "1.2.3"] {
        refused(release.run(&["wait", package], &[]), "use: ");
        assert_eq!(views(&release), (0, 0), "{package}");
    }
}

const RELEASE: &str = ".github/workflows/release.yml";

/// The lines of one job of a workflow.
fn job(workflow: &str, name: &str) -> Vec<String> {
    workflow
        .lines()
        .skip_while(|line| *line != format!("  {name}:"))
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with("    "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn only_a_pushed_tag_of_this_repository_starts_a_job_that_writes() {
    const ONLY: &str = "    if: github.event_name == 'push' && github.repository == \
                        'dean0x/townhall' && startsWith(github.ref, 'refs/tags/v')";
    let workflow = done(fs::read_to_string(Path::new(REPO).join(RELEASE)));
    assert!(workflow.contains("\npermissions: {}\n"));
    let names: Vec<&str> = workflow
        .lines()
        .skip_while(|line| *line != "jobs:")
        .filter_map(|line| line.strip_prefix("  ")?.strip_suffix(':'))
        .filter(|name| !name.starts_with([' ', '#']))
        .collect();
    assert_eq!(
        names,
        [
            "guard",
            "build",
            "check",
            "attest",
            "release",
            "publish",
            "install",
            "try-install"
        ]
    );
    for name in names {
        let lines = job(&workflow, name);
        let writes = lines
            .iter()
            .any(|line| line.trim_end().ends_with(": write"));
        assert_eq!(
            writes,
            ["attest", "release", "publish"].contains(&name),
            "{name}"
        );
        if writes {
            assert!(lines.iter().any(|line| line == ONLY), "{name}");
        }
        assert_eq!(
            lines.iter().any(|line| line == "    environment: release"),
            ["release", "publish"].contains(&name),
            "{name}"
        );
    }
}

#[test]
fn the_release_script_refuses_a_version_or_a_folder_that_it_can_not_use() {
    let release = Release::new("1.2");
    refused(
        release.run(&["guard"], &[]),
        "Cargo.toml has no version of the form X.Y.Z or X.Y.Z-rc.N",
    );
    refused(
        release.run(&["files", ".", "1.2.3/x"], &[]),
        "not a version: 1.2.3/x",
    );
    refused(
        release.run(&["files", "gone", "1.2.3"], &[]),
        "no folder of release files: gone",
    );
    refused(release.run(&["files", "."], &[]), "use: ");
    assert_eq!(release.calls(), [""; 0]);
}
