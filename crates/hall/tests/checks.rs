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
            "Or https://github.com/dean0x/townhall-next.\n",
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
fn the_workflow_check_drops_no_pass_in_silence() {
    let home = Home::new();
    let tree = copy(&home);
    let security = tree.join("SECURITY.md");
    let text = done(fs::read_to_string(&security));
    let without: String = text
        .lines()
        .filter(|line| !line.contains("townhall-next"))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_ne!(without, text);
    done(fs::write(&security, without));
    assert_eq!(
        check(&home, &tree),
        (
            Some(1),
            "check-workflows.sh: the line of the report link is gone, so remove its pass from this \
             script: SECURITY.md\n"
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
