use std::{env, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    // In linked worktrees HEAD and the branch ref live in different directories.
    for name in [
        Some("HEAD".into()),
        git(&["symbolic-ref", "-q", "HEAD"]),
        Some("packed-refs".into()),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(path) = git(&["rev-parse", "--git-path", &name])
            && std::path::Path::new(&path).is_file()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let head = git(&["rev-parse", "--verify", "HEAD"]);
    let ci = env::var("GITHUB_SHA").ok().filter(|s| !s.is_empty());
    if let (Some(local), Some(requested)) = (&head, &ci) {
        assert_eq!(local, requested, "The checkout does not match GITHUB_SHA");
    }
    let commit = head.or(ci).unwrap_or_default();
    assert!(
        commit.is_empty() || (commit.len() == 40 && commit.bytes().all(|c| c.is_ascii_hexdigit()))
    );
    println!("cargo:rustc-env=NEN_BUILD_COMMIT={commit}");
    // The original updater and the Watch together server both require SemVer.
    // Prefix the hash so an all-digit SHA with leading zeros stays valid.
    let short = commit.get(..7).unwrap_or("dev");
    println!("cargo:rustc-env=NEN_WIRE_VERSION=0.0.0-g{short}");
}
