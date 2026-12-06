use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use tempfile::TempDir;

fn fini_cmd() -> Command {
    // Not the inherited cwd: cargo runs tests from the package root, a git repo, so a
    // developer's fini.toml there would leak into every test via the upward config search.
    //
    // The shared cwd is writable: a test running a mutating mode (e.g. --init) must set its own
    // .current_dir(...).
    static HERMETIC_CWD: OnceLock<TempDir> = OnceLock::new();
    let cwd = HERMETIC_CWD.get_or_init(|| {
        let dir = tempfile::Builder::new()
            .prefix("fini-it-cwd-")
            .tempdir()
            .unwrap();
        // Walk the canonical ancestors too: a TMPDIR symlinked into a repo, or macOS
        // `/var -> /private/var`, hides the real parents from the lexical walk.
        let real = dir.path().canonicalize().unwrap_or_else(|e| {
            panic!(
                "cannot canonicalize hermetic cwd {}: {e}",
                dir.path().display()
            )
        });
        let shown = if real == dir.path() {
            dir.path().display().to_string()
        } else {
            format!("{} -> {}", dir.path().display(), real.display())
        };
        for ancestor in dir.path().ancestors().chain(real.ancestors()) {
            for marker in [".git", ".editorconfig"] {
                match ancestor.join(marker).try_exists() {
                    Ok(false) => {}
                    Ok(true) => panic!(
                        "integration tests need a hermetic cwd, but {} contains `{marker}` \
                         (an ancestor of the temp dir {shown}). Point TMPDIR at a directory \
                         outside any git repo / .editorconfig tree.",
                        ancestor.display(),
                    ),
                    Err(e) => panic!(
                        "cannot check {}/{marker} for the hermetic cwd guard: {e}",
                        ancestor.display(),
                    ),
                }
            }
        }
        dir
    });
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fini"));
    cmd.current_dir(cwd.path());
    cmd
}

#[test]
fn test_version_output_shape_is_stable() {
    let output = fini_cmd().arg("--version").output().unwrap();
    assert_eq!(output.status.code(), Some(0));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = stdout
        .trim()
        .strip_prefix("fini ")
        .unwrap_or_else(|| panic!("version output must start with 'fini ': {stdout}"));
    let parts: Vec<&str> = version.split('.').collect();
    assert_eq!(parts.len(), 3, "version must be X.Y.Z: {version}");
    for part in parts {
        part.parse::<u32>()
            .unwrap_or_else(|_| panic!("non-numeric version component {part:?}: {version}"));
    }
}

#[test]
fn test_check_mode_no_modification() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");

    assert!(!output.status.success());
}

#[test]
fn test_check_mode_exit_code_0_when_no_problems() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[test]
fn test_quiet_mode_output() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd()
        .arg("--quiet")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("test.txt"));
    assert!(!stdout.contains("Fixed:"));
}

#[test]
fn test_normal_mode_fixes_files() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\n");

    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Fixed:"));
}

#[test]
fn test_diff_mode_shows_changes() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("---"));
    assert!(stdout.contains("+++"));
}

#[test]
fn test_skip_binary_files() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("binary.bin");
    fs::write(&file, b"hello\x00world").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(fs::read(&file).unwrap(), b"hello\x00world");

    assert!(output.status.success());
}

#[test]
fn test_fix_trailing_whitespace() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello   \nworld\t\n").unwrap();

    fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\nworld\n");
}

#[test]
fn test_fix_crlf_line_endings() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "line1\r\nline2\r\n").unwrap();

    fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "line1\nline2\n");
}

#[test]
fn test_fix_fullwidth_space() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\u{3000}world\n").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "hello world\n");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Warning:"));
    assert!(stdout.contains("full-width space"));
}

#[test]
fn test_multiple_files() {
    let dir = TempDir::new().unwrap();
    let file1 = dir.path().join("file1.txt");
    let file2 = dir.path().join("file2.txt");
    fs::write(&file1, "hello").unwrap();
    fs::write(&file2, "world").unwrap();

    fini_cmd()
        .arg(file1.to_str().unwrap())
        .arg(file2.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file1).unwrap(), "hello\n");
    assert_eq!(fs::read_to_string(&file2).unwrap(), "world\n");
}

#[test]
fn test_many_files_preserve_order_and_identity_across_chunks() {
    // More files than CHUNK_SIZE (src/lib.rs) so the run spans several chunks. Explicit CLI
    // args, not a directory walk: walk order is filesystem-dependent.
    let dir = TempDir::new().unwrap();
    let file_count = 600;
    let mut cmd = fini_cmd();
    cmd.arg("--quiet");
    for i in 0..file_count {
        let path = dir.path().join(format!("file{i:04}.txt"));
        fs::write(&path, format!("content-{i}")).unwrap();
        cmd.arg(&path);
    }

    let output = cmd.output().unwrap();
    assert!(output.status.success());

    for i in 0..file_count {
        let content = fs::read_to_string(dir.path().join(format!("file{i:04}.txt"))).unwrap();
        assert_eq!(
            content,
            format!("content-{i}\n"),
            "mismatch for file{i:04}.txt"
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let indices: Vec<usize> = stdout
        .lines()
        .map(|line| {
            let name = Path::new(line.trim())
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap();
            name.strip_prefix("file").unwrap().parse().unwrap()
        })
        .collect();
    let expected: Vec<usize> = (0..file_count).collect();
    assert_eq!(
        indices, expected,
        "output order must match input walk order"
    );
}

#[test]
fn test_directory_recursive() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("file1.txt"), "hello").unwrap();
    fs::create_dir(dir.path().join("subdir")).unwrap();
    fs::write(dir.path().join("subdir/file2.txt"), "world").unwrap();

    fini_cmd()
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(
        fs::read_to_string(dir.path().join("file1.txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("subdir/file2.txt")).unwrap(),
        "world\n"
    );
}

#[test]
fn test_init_creates_config_file() {
    let dir = TempDir::new().unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--init")
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        "Created fini.toml"
    );

    let config_path = dir.path().join("fini.toml");
    assert!(config_path.exists());

    let content = fs::read_to_string(&config_path).unwrap();
    assert!(content.contains("[normalize]"));
    assert!(content.contains("max_blank_lines"));
}

#[test]
fn test_init_fails_if_config_exists() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("fini.toml");
    fs::write(&config_path, "existing").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--init")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn test_init_does_not_write_through_a_dangling_symlink() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("elsewhere.toml");
    std::os::unix::fs::symlink(&target, dir.path().join("fini.toml")).unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--init")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(
        !target.exists(),
        "the template must not be written through the symlink"
    );
}

#[test]
fn test_config_file_enables_fix_code_blocks() {
    let dir = TempDir::new().unwrap();

    let config_path = dir.path().join("fini.toml");
    fs::write(
        &config_path,
        r#"
[normalize]
fix_code_blocks = true
"#,
    )
    .unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "```rust\nfn main() {}\n```\n").unwrap();

    fini_cmd()
        .current_dir(dir.path())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "fn main() {}\n");
}

#[test]
fn test_cli_overrides_config_file() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\nmax_blank_lines = 1\n",
    )
    .unwrap();
    let file = dir.path().join("test.txt");
    let three_blank_lines = "a\n\n\n\nb\n";
    let run = |flags: &[&str]| -> String {
        fs::write(&file, three_blank_lines).unwrap();
        let output = fini_cmd()
            .current_dir(dir.path())
            .args(flags)
            .arg("test.txt")
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{flags:?}: {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::read_to_string(&file).unwrap()
    };

    assert_eq!(
        run(&[]),
        "a\n\nb\n",
        "the config file's limit must apply (the default is no limit)"
    );
    // The looser value on the CLI: a "stricter value wins" merge would
    // still collapse the blank lines.
    assert_eq!(
        run(&["--max-blank-lines", "3"]),
        three_blank_lines,
        "the CLI limit must win over the config file's"
    );
}

#[test]
fn test_config_file_keeps_zero_width() {
    let dir = TempDir::new().unwrap();

    let config_path = dir.path().join("fini.toml");
    fs::write(
        &config_path,
        r#"
[normalize]
remove_zero_width = false
"#,
    )
    .unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\u{200B}world\n").unwrap();

    fini_cmd()
        .current_dir(dir.path())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\u{200B}world\n");
}

#[test]
fn test_explicit_config_path() {
    let dir = TempDir::new().unwrap();

    let config_dir = dir.path().join("config");
    fs::create_dir(&config_dir).unwrap();
    let config_path = config_dir.join("custom.toml");
    fs::write(
        &config_path,
        r#"
[normalize]
fix_code_blocks = true
"#,
    )
    .unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "```rust\ncode\n```\n").unwrap();

    fini_cmd()
        .arg("--config")
        .arg(config_path.to_str().unwrap())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "code\n");
}

#[test]
fn test_config_max_blank_lines() {
    let dir = TempDir::new().unwrap();

    let config_path = dir.path().join("fini.toml");
    fs::write(
        &config_path,
        r#"
[normalize]
max_blank_lines = 1
"#,
    )
    .unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "line1\n\n\n\nline2\n").unwrap();

    fini_cmd()
        .current_dir(dir.path())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file).unwrap(), "line1\n\nline2\n");
}

#[test]
fn test_fix_then_check_idempotent_with_blank_limit_and_code_blocks() {
    let dir = TempDir::new().unwrap();

    let config_path = dir.path().join("fini.toml");
    fs::write(
        &config_path,
        r#"
[normalize]
max_blank_lines = 1
fix_code_blocks = true
"#,
    )
    .unwrap();

    let file = dir.path().join("sample.md");
    fs::write(&file, "a\n\n```py\n\nb\n").unwrap();

    let fix_output = fini_cmd()
        .current_dir(dir.path())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(fix_output.status.success());

    let check_output = fini_cmd()
        .current_dir(dir.path())
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(
        check_output.status.success(),
        "check failed after fix: {}",
        String::from_utf8_lossy(&check_output.stdout)
    );
}

#[test]
fn test_invalid_config_toml_exits_2() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("fini.toml");
    fs::write(&config_path, "invalid toml {{{\n").unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Error"), "stderr: {stderr}");
}

#[cfg(unix)]
#[test]
fn test_discovered_config_symlink_is_ignored_with_a_warning() {
    let outside = TempDir::new().unwrap();
    let target = outside.path().join("target");
    fs::write(&target, "LEAK=marker-value\n").unwrap();

    let dir = TempDir::new().unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join("fini.toml")).unwrap();
    let file = dir.path().join("clean.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--quiet")
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "the run must continue with defaults: {stderr}"
    );
    assert!(
        stderr.contains("Warning: ignoring") && stderr.contains("fini.toml"),
        "missing warning, which --quiet must not suppress: {stderr}"
    );
    assert!(
        !stderr.contains("marker-value"),
        "the symlink target's content must not be echoed: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn test_discovery_skips_a_symlinked_config_and_uses_the_one_above() {
    let root = TempDir::new().unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    fs::write(root.path().join("fini.toml"), "exclude = [\"keep.txt\"]\n").unwrap();
    let pkg = root.path().join("pkg");
    fs::create_dir(&pkg).unwrap();
    std::os::unix::fs::symlink("../fini.toml", pkg.join("fini.toml")).unwrap();
    let file = pkg.join("keep.txt");
    fs::write(&file, "a  \n").unwrap();

    let output = fini_cmd()
        .current_dir(&pkg)
        .arg("--quiet")
        .arg(".")
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Warning: ignoring") && stderr.contains("fini.toml"),
        "missing warning for the symlink: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "a  \n",
        "the root config's exclude must still apply: {stderr}"
    );
}

#[test]
fn test_directory_named_fini_toml_is_skipped_with_a_warning() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("fini.toml")).unwrap();
    let file = dir.path().join("clean.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--quiet")
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(stderr.contains("Warning: ignoring"), "stderr: {stderr}");
}

#[cfg(unix)]
#[test]
fn test_dangling_fini_toml_symlink_is_warned_about() {
    let dir = TempDir::new().unwrap();
    std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("fini.toml")).unwrap();
    let file = dir.path().join("clean.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--quiet")
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(stderr.contains("Warning: ignoring"), "stderr: {stderr}");
}

#[cfg(unix)]
#[test]
fn test_explicit_config_symlink_is_still_read() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("real.toml");
    fs::write(&target, "[normalize]\nfix_code_blocks = true\n").unwrap();
    let link = dir.path().join("link.toml");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "```rust\ncode\n```\n").unwrap();

    let output = fini_cmd()
        .arg("--config")
        .arg(link.to_str().unwrap())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "code\n");
}

#[test]
fn test_invalid_config_toml_escapes_terminal_controls() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("fini.toml"), "x = \x1b[2J o\rops\r\n").unwrap();
    fs::write(dir.path().join("test.txt"), "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--check")
        .arg(".")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    for raw in [0x1b_u8, b'\r'] {
        assert!(
            !output.stderr.contains(&raw),
            "raw control byte {raw:#04x} in stderr: {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("\\x1b[2J"), "stderr: {stderr}");
    assert!(
        stderr.contains("o\\rops\n"),
        "the lone CR is shown escaped and the CRLF's CR is dropped: {stderr:?}"
    );
    assert!(
        stderr.contains("\n    |"),
        "the toml snippet must keep its line layout: {stderr}"
    );
}

#[test]
fn test_invalid_config_toml_cannot_forge_an_output_line() {
    let dir = TempDir::new().unwrap();
    // toml decodes the `\n` in the quoted key and echoes the key in its
    // "unknown field" message.
    fs::write(dir.path().join("fini.toml"), "\"zz\\nError: forged\" = 1\n").unwrap();
    fs::write(dir.path().join("test.txt"), "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--check")
        .arg(".")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("forged"), "stderr: {stderr}");
    let lines_at_column_0: Vec<&str> = stderr
        .lines()
        .skip(1)
        .filter(|line| !line.starts_with(' '))
        .collect();
    assert!(
        lines_at_column_0.is_empty(),
        "only the first line of the error may start at column 0: {stderr:?}"
    );
}

#[test]
fn test_editorconfig_warning_escapes_terminal_controls() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join(".editorconfig"),
        "[*]\nend_of_line = \x1b[2Jcrlf\n",
    )
    .unwrap();
    fs::write(dir.path().join("test.txt"), "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "."])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(
        !output.stderr.contains(&0x1b),
        "raw ESC in stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("end_of_line=\\x1b[2jcrlf"),
        "the warning must still show the value, escaped: {stderr:?}"
    );
}

#[test]
fn test_config_unknown_key_exits_2() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("fini.toml");
    fs::write(&config_path, "[normalize]\nmax_blank_line = 2\n").unwrap();

    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Error"), "stderr: {stderr}");
}

#[test]
fn test_explicit_config_path_missing_exits_2() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .arg("--config")
        .arg(dir.path().join("does-not-exist.toml").to_str().unwrap())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Error"), "stderr: {stderr}");
}

#[test]
fn test_cli_detects_todo_in_check_mode() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.rs");
    fs::write(&file, "// TODO: fix this later\nfn main() {}\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TODO"));
}

#[test]
fn test_cli_detects_debug_code_in_check_mode() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.js");
    fs::write(&file, "console.log('debug');\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("console.log"));
}

#[test]
fn test_cli_detects_secret_pattern() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.py");
    fs::write(&file, "API_KEY = \"sk_live_abcd12345678\"\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("secret"));
}

#[test]
fn test_cli_detects_long_lines() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, format!("{}\n", "a".repeat(150))).unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--max-line-length")
        .arg("120")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("too long"));
}

#[test]
fn test_cli_disable_todo_detection() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.rs");
    fs::write(&file, "// TODO: fix this later\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--no-detect-todos")
        .arg("--no-detect-debug")
        .arg("--no-detect-secrets")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[test]
fn test_cli_strict_debug_includes_console_error() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.js");
    fs::write(&file, "console.error('error');\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--strict-debug")
        .arg("--no-detect-todos")
        .arg("--no-detect-secrets")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("debug code 'console.error'"),
        "console.error must be flagged in strict mode: {stdout:?}"
    );
}

#[test]
fn test_each_no_detect_flag_turns_off_exactly_its_detection() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("all.js");
    fs::write(
        &file,
        "// TODO: a\n// FIXME: b\nconsole.log(c);\npassword = \"hunter2hunter2\"\n",
    )
    .unwrap();
    let detections = [
        ("--no-detect-todos", "TODO comment"),
        ("--no-detect-fixmes", "FIXME comment"),
        ("--no-detect-debug", "debug code"),
        ("--no-detect-secrets", "potential secret"),
    ];

    for (flag, disabled) in detections {
        let output = fini_cmd()
            .args(["--check", flag])
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{flag}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        for (_, label) in detections {
            assert_eq!(
                stdout.contains(label),
                label != disabled,
                "{flag} must turn off {disabled:?} and nothing else: {stdout:?}"
            );
        }
    }
}

#[test]
fn test_keep_leading_blanks_and_fix_code_blocks_flags() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    let run = |content: &str, flags: &[&str]| -> String {
        fs::write(&file, content).unwrap();
        let output = fini_cmd().args(flags).arg(&file).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{flags:?}");
        fs::read_to_string(&file).unwrap()
    };

    assert_eq!(run("\n\nx\n", &[]), "x\n");
    assert_eq!(run("\n\nx\n", &["--keep-leading-blanks"]), "\n\nx\n");

    assert_eq!(run("```rust\nx\n```\n", &[]), "```rust\nx\n```\n");
    assert_eq!(run("```rust\nx\n```\n", &["--fix-code-blocks"]), "x\n");
}

#[test]
fn test_cli_default_excludes_console_error() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.js");
    fs::write(&file, "console.error('error');\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--no-detect-todos")
        .arg("--no-detect-secrets")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[test]
fn test_config_file_controls_detections() {
    let dir = TempDir::new().unwrap();

    let config_path = dir.path().join("fini.toml");
    fs::write(
        &config_path,
        r#"
[normalize]
detect_todos = false
detect_debug = false
detect_secrets = false
"#,
    )
    .unwrap();

    let file = dir.path().join("test.rs");
    fs::write(&file, "// TODO: fix this\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[test]
fn test_invalid_exclude_pattern_fails_closed() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("f.md");
    fs::write(&file, "hello   \n").unwrap();

    let output = fini_cmd()
        .arg("--exclude")
        .arg("[invalid")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invalid exclude pattern"),
        "stderr: {stderr}"
    );

    assert_eq!(fs::read_to_string(&file).unwrap(), "hello   \n");
}

#[test]
fn test_exit_code_0_on_success() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_exit_code_1_on_check_mode_problems() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn test_check_mode_reports_extra_trailing_newlines_with_crlf() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "X\r\n\r\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("extra trailing newline(s) removed"),
        "expected extra trailing newline(s) removed message, got: {stdout}"
    );
}

#[test]
fn test_check_mode_reports_original_line_number_after_leading_blanks_removed() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("c.txt");
    fs::write(&file, "\n\n\n// TODO: fix this\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("TODO comment at line 4"),
        "expected TODO reported at original line 4, got: {stdout}"
    );
}

#[test]
fn test_exit_code_2_on_invalid_exclude_pattern() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .arg("--exclude")
        .arg("[invalid")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn test_exit_code_2_on_write_permission_error() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let file = dir.path().join("readonly.txt");
    fs::write(&file, "hello   \n").unwrap();

    let mut perms = fs::metadata(&file).unwrap().permissions();
    perms.set_mode(0o444);
    fs::set_permissions(&file, perms.clone()).unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    perms.set_mode(0o644);
    fs::set_permissions(&file, perms).unwrap();

    assert_eq!(output.status.code(), Some(2));

    let stderr = String::from_utf8_lossy(&output.stderr);
    // The mode-bit guard's own message: for a non-root user the open-for-write probe rejects a
    // 0444 file too, so a generic write-error match would pass with this guard removed.
    assert!(stderr.contains("read-only file"), "stderr: {stderr}");
}

// issue #100: mode 0644 says writable but the process cannot write. A second uid is
// unavailable, so macOS chflags uchg stands in; it also blocks the rename, hence the stderr
// assertion below.
#[cfg(target_os = "macos")]
#[test]
fn test_issue_100() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let dir = TempDir::new().unwrap();
    let file = dir.path().join("locked.txt");
    fs::write(&file, "hello   \n").unwrap();

    let mut perms = fs::metadata(&file).unwrap().permissions();
    perms.set_mode(0o644);
    fs::set_permissions(&file, perms).unwrap();
    assert!(Command::new("chflags")
        .arg("uchg")
        .arg(&file)
        .status()
        .unwrap()
        .success());
    // Clears the immutable flag on drop even if a later assertion panics,
    // so a failure here doesn't leave an undeletable file behind for
    // TempDir's own Drop to fail on.
    struct ClearImmutableOnDrop(std::path::PathBuf);
    impl Drop for ClearImmutableOnDrop {
        fn drop(&mut self) {
            let _ = Command::new("chflags").arg("nouchg").arg(&self.0).status();
        }
    }
    let _clear_on_drop = ClearImmutableOnDrop(file.clone());

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(
        output.status.code(),
        Some(2),
        "mode bits alone (0644) must not be trusted as proof of writability"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot open for write"),
        "the write-probe guard, not just a later rename failure, must be what rejects this: {stderr}"
    );
}

#[test]
fn test_exclude_pattern_skips_matching_files() {
    let dir = TempDir::new().unwrap();
    let file1 = dir.path().join("keep.txt");
    let file2 = dir.path().join("skip.min.js");
    fs::write(&file1, "hello").unwrap();
    fs::write(&file2, "world").unwrap();

    fini_cmd()
        .arg("--exclude")
        .arg("*.min.js")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file1).unwrap(), "hello\n");
    assert_eq!(fs::read_to_string(&file2).unwrap(), "world");
}

#[test]
fn test_exclude_directory_pattern() {
    let dir = TempDir::new().unwrap();
    let vendor_dir = dir.path().join("vendor");
    fs::create_dir(&vendor_dir).unwrap();
    let file1 = dir.path().join("main.txt");
    let file2 = vendor_dir.join("lib.txt");
    fs::write(&file1, "hello").unwrap();
    fs::write(&file2, "world").unwrap();

    fini_cmd()
        .arg("--exclude")
        .arg("vendor/")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file1).unwrap(), "hello\n");
    assert_eq!(fs::read_to_string(&file2).unwrap(), "world");
}

#[test]
fn test_config_exclude_patterns() {
    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("fini.toml");
    fs::write(
        &config_path,
        r#"
exclude = ["*.log"]
"#,
    )
    .unwrap();

    let file1 = dir.path().join("main.txt");
    let file2 = dir.path().join("debug.log");
    fs::write(&file1, "hello").unwrap();
    fs::write(&file2, "world").unwrap();

    fini_cmd()
        .current_dir(dir.path())
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(fs::read_to_string(&file1).unwrap(), "hello\n");
    assert_eq!(fs::read_to_string(&file2).unwrap(), "world");
}

#[test]
fn test_exclude_applies_to_explicit_relative_file() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("main.txt"), "hello").unwrap();
    fs::write(dir.path().join("vendor/lib.txt"), "world").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--exclude", "vendor/", "main.txt", "vendor/lib.txt"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("main.txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("vendor/lib.txt")).unwrap(),
        "world",
        "an explicitly passed file under an excluded directory must stay untouched"
    );
}

#[test]
fn test_dot_prefix_of_explicit_file_is_not_matched_by_exclude() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("main.txt"), "hello").unwrap();
    fs::write(dir.path().join("sub/other.txt"), "world").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path().join("sub"))
        .args(["--exclude", ".*", "./other.txt", "../main.txt"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("sub/other.txt")).unwrap(),
        "world\n",
        "the `.` in `./other.txt` is not a hidden directory"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("main.txt")).unwrap(),
        "hello\n",
        "the `..` in `../main.txt` is not a hidden directory"
    );
}

#[test]
fn test_config_exclude_applies_to_explicit_absolute_file() {
    // Not canonicalized: on macOS the temp dir is reached through the
    // `/var -> /private/var` symlink, so the arguments are spelled
    // differently from fini's own cwd (issue #273).
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("fini.toml"), "exclude = [\"tests/fixtures/\"]\n").unwrap();
    fs::create_dir_all(root.join("tests/fixtures")).unwrap();
    fs::create_dir_all(root.join("other/tests/fixtures")).unwrap();
    let excluded = root.join("tests/fixtures/sample.txt");
    let not_anchored = root.join("other/tests/fixtures/sample.txt");
    fs::write(&excluded, "world").unwrap();
    fs::write(&not_anchored, "hello").unwrap();

    let output = fini_cmd()
        .current_dir(root)
        .arg(&excluded)
        .arg(&not_anchored)
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(&excluded).unwrap(), "world");
    assert_eq!(fs::read_to_string(&not_anchored).unwrap(), "hello\n");
}

#[test]
fn test_issue_273_file_outside_cwd_is_scanned_despite_matching_directory_name() {
    let base = TempDir::new().unwrap();
    fs::create_dir(base.path().join("proj")).unwrap();
    fs::create_dir(base.path().join("vendor")).unwrap();
    let outside = base.path().join("vendor/lib.txt");
    fs::write(&outside, "world").unwrap();

    let output = fini_cmd()
        .current_dir(base.path().join("proj"))
        .args(["--exclude", "vendor/", "../vendor/lib.txt"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(&outside).unwrap(),
        "world\n",
        "a file named from outside the cwd must not be skipped by a directory above the scan"
    );
}

#[cfg(unix)]
#[test]
fn test_file_behind_symlinked_directory_leaving_cwd_stays_excluded() {
    let base = TempDir::new().unwrap();
    fs::create_dir(base.path().join("proj")).unwrap();
    fs::create_dir(base.path().join("big")).unwrap();
    let target = base.path().join("big/x.csv");
    fs::write(&target, "a,b").unwrap();
    std::os::unix::fs::symlink("../big", base.path().join("proj/data")).unwrap();

    let output = fini_cmd()
        .current_dir(base.path().join("proj"))
        .args(["--exclude", "data/", "data/x.csv"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "a,b",
        "data/ must keep a file reached through the data symlink from being rewritten"
    );
}

#[test]
fn test_file_outside_cwd_is_excluded_by_a_file_name_pattern() {
    let base = TempDir::new().unwrap();
    fs::create_dir(base.path().join("proj")).unwrap();
    fs::create_dir(base.path().join("other")).unwrap();
    let outside = base.path().join("other/golden.snap");
    fs::write(&outside, "world").unwrap();

    let output = fini_cmd()
        .current_dir(base.path().join("proj"))
        .args(["--exclude", "*.snap", "../other/golden.snap"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(fs::read_to_string(&outside).unwrap(), "world");
}

#[test]
fn test_issue_274_excluded_arguments_are_counted_and_listed_with_verbose() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("main.txt"), "hello\n").unwrap();
    fs::write(dir.path().join("vendor/lib.txt"), "trailing \n").unwrap();
    fs::write(dir.path().join("skip.min.js"), "trailing \n").unwrap();
    let run = |extra: &[&str]| {
        let output = fini_cmd()
            .current_dir(dir.path())
            .args(["--check", "--no-color", "--exclude", "vendor/"])
            .args(["--exclude", "*.min.js"])
            .args(extra)
            .args(["main.txt", "vendor", "skip.min.js"])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "stderr: {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let summary_only = run(&[]);
    assert!(
        summary_only.contains("2 arguments excluded (see --verbose)"),
        "{summary_only:?}"
    );
    assert!(
        !summary_only.contains("Skipping excluded"),
        "the list is for --verbose: {summary_only:?}"
    );

    let verbose = run(&["--verbose"]);
    for line in [
        "Skipping excluded: vendor\n",
        "Skipping excluded: skip.min.js\n",
        "2 arguments excluded (see --verbose)",
    ] {
        assert!(verbose.contains(line), "missing {line:?} in {verbose:?}");
    }

    let quiet = run(&["--quiet"]);
    assert!(
        !quiet.contains("arguments excluded") && !quiet.contains("Skipping excluded"),
        "--quiet prints neither the count nor the list: {quiet:?}"
    );
}

#[test]
fn test_issue_274_no_excluded_argument_means_no_summary_part() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("main.txt"), "hello\n").unwrap();
    fs::write(dir.path().join("vendor/lib.txt"), "trailing \n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "--no-color", "--exclude", "vendor/", "."])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("arguments excluded"),
        "an entry a walk filters is not an excluded argument: {stdout:?}"
    );
}

#[test]
fn test_issue_275_exclude_is_anchored_at_cwd_for_a_directory_argument() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("src/gen")).unwrap();
    fs::write(dir.path().join("src/a.txt"), "hello").unwrap();
    fs::write(dir.path().join("src/gen/x.txt"), "world").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--exclude", "src/gen/", "src"])
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("src/a.txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("src/gen/x.txt")).unwrap(),
        "world",
        "`fini src` must exclude src/gen/ the same way `fini .` does"
    );
}

#[test]
fn test_issue_275_excluded_directory_argument_scans_nothing() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("vendor/lib.txt"), "trailing \n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "--exclude", "vendor/", "vendor"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no files matched"),
        "an excluded directory argument must say it scanned nothing: {stderr:?}"
    );
}

#[test]
fn test_check_exits_zero_when_only_explicit_file_is_excluded() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("skip.min.js"), "trailing \n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "--exclude", "*.min.js", "skip.min.js"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no files matched"),
        "a run whose only target was excluded must say it scanned nothing: {stderr:?}"
    );
}

#[test]
fn test_ignore_inline_todo_check_mode() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.rs");
    fs::write(&file, "// TODO: fix this fini:ignore\nfn main() {}\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[test]
fn test_ignore_next_line_check_mode() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.rs");
    fs::write(
        &file,
        "// fini:ignore-next-line\n// TODO: fix this\nfn main() {}\n",
    )
    .unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
}

#[test]
fn test_ignore_selective_suppresses_only_specified() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.js");
    fs::write(&file, "console.log('x'); // TODO: fix fini:ignore debug\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TODO"));
}

#[test]
fn test_ignore_in_fix_mode_suppresses_warning() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.rs");
    fs::write(&file, "// TODO: intentional fini:ignore\n").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("TODO"));
}

#[test]
fn test_diff_masks_secret_lines() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.env");
    fs::write(&file, "password = \"supersecret123\"\ncode here   \n").unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("supersecret123"),
        "raw secret leaked into diff output: {stdout}"
    );
    assert!(
        stdout.contains("[line masked: potential hardcoded secret]"),
        "masked placeholder missing: {stdout}"
    );
}

#[test]
fn test_diff_masks_secret_split_by_zero_width_in_file_mode() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.env");
    fs::write(
        &file,
        "password = \"hunter\u{200B}2hunter2\"\ncode here   \n",
    )
    .unwrap();

    for keep in [false, true] {
        let mut cmd = fini_cmd();
        cmd.arg("--diff");
        if keep {
            cmd.arg("--keep-zero-width");
        }
        let output = cmd.arg(file.to_str().unwrap()).output().unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for text in [&stdout, &stderr] {
            assert!(
                !text.contains("hunter2hunter2") && !text.contains("hunter\u{200B}2hunter2"),
                "raw secret leaked (keep_zero_width={keep}): {text}"
            );
        }
        assert!(
            stdout.contains("[line masked: potential hardcoded secret]"),
            "masked placeholder missing (keep_zero_width={keep}): {stdout}"
        );
    }
}

#[test]
fn test_check_diff_masks_secret_split_by_zero_width_in_file_mode() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.env");
    fs::write(
        &file,
        "password = \"hunter\u{200B}2hunter2\"\ncode here   \n",
    )
    .unwrap();

    for keep in [false, true] {
        let mut cmd = fini_cmd();
        cmd.arg("--check").arg("--diff");
        if keep {
            cmd.arg("--keep-zero-width");
        }
        let output = cmd.arg(file.to_str().unwrap()).output().unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for text in [&stdout, &stderr] {
            assert!(
                !text.contains("hunter2hunter2") && !text.contains("hunter\u{200B}2hunter2"),
                "raw secret leaked (keep_zero_width={keep}): {text}"
            );
        }
        assert!(
            stdout.contains("[line masked: potential hardcoded secret]"),
            "masked placeholder missing (keep_zero_width={keep}): {stdout}"
        );
    }
}

#[test]
fn test_diff_masks_the_whole_private_key_block() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("key.txt");
    fs::write(
        &file,
        "-----BEGIN RSA PRIVATE KEY-----\nFAKEFAKEFAKE0001 \nFAKEFAKEFAKE0002 \n-----END RSA PRIVATE KEY-----\ntrailing \n",
    )
    .unwrap();

    for mode in [&["--check", "--diff"][..], &["--diff"][..]] {
        let output = fini_cmd()
            .args(mode)
            .arg("--no-color")
            .arg(&file)
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for text in [&stdout, &stderr] {
            assert!(
                !text.contains("FAKEFAKEFAKE"),
                "key body leaked ({mode:?}): {text}"
            );
        }
        assert!(
            stdout.contains("[line masked: potential private key]"),
            "masked placeholder missing ({mode:?}): {stdout}"
        );
        assert!(
            stdout.contains("-trailing \n+trailing\n"),
            "a change after the END line must still be shown ({mode:?}): {stdout}"
        );
        assert_eq!(
            stdout.matches("potential secret (private key)").count(),
            1,
            "detection stays one finding, at the BEGIN line ({mode:?}): {stdout}"
        );
    }
}

#[test]
fn test_diff_masks_secret_split_by_other_invisible_chars() {
    let dir = TempDir::new().unwrap();
    for invisible in ['\u{00AD}', '\u{2062}', '\u{FE0F}', '\u{2066}'] {
        let file = dir.path().join("test.env");
        let raw =
            format!("aws_access_key_id = \"AKIAABCD{invisible}EFGHIJKLMNOP\"\ncode here   \n");
        fs::write(&file, &raw).unwrap();

        for check in [false, true] {
            let mut cmd = fini_cmd();
            if check {
                cmd.arg("--check");
            }
            let output = cmd
                .arg("--diff")
                .arg(file.to_str().unwrap())
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            for text in [&stdout, &stderr] {
                assert!(
                    !text.contains("AKIAABCD") && !text.contains("EFGHIJKLMNOP"),
                    "raw secret leaked (U+{:04X}, check={check}): {text}",
                    invisible as u32
                );
            }
            assert!(
                stdout.contains("[line masked: potential"),
                "masked placeholder missing (U+{:04X}, check={check}): {stdout}",
                invisible as u32
            );
        }
    }
}

#[test]
fn test_check_keep_zero_width_reports_split_secret() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.env");
    fs::write(&file, "password = \"hunter\u{200B}2hunter2\"\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--keep-zero-width")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("potential secret"),
        "split secret not reported: {stdout}"
    );
    assert!(stdout.contains("line 1"), "wrong line: {stdout}");
}

#[test]
fn test_stdin_check_diff_masks_secret_split_by_zero_width() {
    use std::io::Write;
    use std::process::Stdio;

    for keep in [false, true] {
        let mut cmd = fini_cmd();
        cmd.arg("--stdin").arg("--check").arg("--diff");
        if keep {
            cmd.arg("--keep-zero-width");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all("password = \"hunter\u{200B}2hunter2\"\nhello   \n".as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for text in [&stdout, &stderr] {
            assert!(
                !text.contains("hunter2hunter2") && !text.contains("hunter\u{200B}2hunter2"),
                "raw secret leaked (keep_zero_width={keep}): {text}"
            );
        }
        assert!(
            stderr.contains("[line masked: potential hardcoded secret]"),
            "masked placeholder missing (keep_zero_width={keep}): {stderr}"
        );
    }
}

#[test]
fn test_check_diff_shows_detection_only_problems() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("secret.py");
    fs::write(&file, "password = \"supersecret123\"\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("potential secret"),
        "secret hint missing from --check --diff output: {stdout}"
    );
}

#[test]
fn test_stdin_check_ignore_fullwidth_still_reports_line_1() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all("a\u{3000}b # fini:ignore fullwidth\n".as_bytes())
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("full-width space at line 1"),
        "missing line-1 bullet: {stderr}"
    );
}

#[test]
fn test_fix_kind_only_ignore_hint_printed_once_across_files() {
    let dir = TempDir::new().unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(
            dir.path().join(name),
            "a\u{3000}b # fini:ignore fullwidth\n",
        )
        .unwrap();
    }

    let output = fini_cmd()
        .arg("--check")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr
            .matches("Hint: fini:ignore only suppresses detections")
            .count(),
        1,
        "hint must print exactly once: {stderr}"
    );
    let hint_line = stderr
        .lines()
        .find(|l| l.contains("Hint: fini:ignore"))
        .unwrap();
    assert!(hint_line.contains("cannot be suppressed"), "{hint_line}");
    assert!(
        hint_line.contains("a.txt") || hint_line.contains("b.txt"),
        "hint must name a file: {hint_line}"
    );
    assert!(hint_line.ends_with(" and 1 more)"), "{hint_line}");

    let quiet = fini_cmd()
        .arg("--check")
        .arg("--quiet")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&quiet.stderr).contains("Hint:"));
}

#[test]
fn test_fix_kind_only_ignore_hint_names_single_file() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("only.txt");
    fs::write(&file, "a\u{3000}b # fini:ignore fullwidth\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    let hint_line = stderr
        .lines()
        .find(|l| l.contains("Hint: fini:ignore"))
        .unwrap();
    assert!(hint_line.contains("only.txt"), "{hint_line}");
    assert!(!hint_line.contains("more"), "{hint_line}");
}

#[test]
fn test_stdin_check_fix_kind_only_ignore_prints_hint_unless_quiet() {
    let input = "a\u{3000}b # fini:ignore fullwidth\n".as_bytes();

    let out = run_stdin(&["--check"], input);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Hint: fini:ignore only suppresses detections"),
        "{stderr}"
    );
    assert!(stderr.contains("cannot be suppressed"), "{stderr}");

    let quiet = run_stdin(&["--check", "--quiet"], input);
    assert_eq!(quiet.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&quiet.stderr).contains("Hint:"));
}

#[test]
fn test_ignore_with_detection_kind_prints_no_fix_kind_hint() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "a\u{3000}b # TODO fini:ignore todo\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Hint:"));
}

#[test]
fn test_stdin_check_diff_goes_to_stderr() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .arg("--diff")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"hello   \n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        stderr.contains("--- stdin"),
        "diff missing on stderr: {stderr}"
    );
    assert!(
        stderr.contains("+++ stdin"),
        "diff missing on stderr: {stderr}"
    );
}

#[test]
fn test_diff_mode_previews_without_writing() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello").unwrap();

    let before_content = fs::read(&file).unwrap();
    let before_mtime = fs::metadata(&file).unwrap().modified().unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("---"), "missing diff header: {stdout}");
    assert!(stdout.contains("+++"), "missing diff header: {stdout}");

    let after_content = fs::read(&file).unwrap();
    let after_mtime = fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(
        before_content, after_content,
        "--diff must not modify file content"
    );
    assert_eq!(
        before_mtime, after_mtime,
        "--diff must not touch the file (mtime changed)"
    );

    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_config_disabling_secret_detection_warns_even_in_quiet_mode() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\ndetect_secrets = false\n",
    )
    .unwrap();
    let file = dir.path().join("clean.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--quiet")
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("disables secret detection"),
        "missing security-posture warning: {stderr}"
    );
}

#[test]
fn test_config_lowering_max_file_size_warns_even_in_quiet_mode() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\nmax_file_size = 0\n",
    )
    .unwrap();
    let file = dir.path().join("secret.txt");
    fs::write(&file, "password = \"hunter2hunter2\"\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--quiet")
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("config file lowers max_file_size to 0 bytes"),
        "missing security-posture warning: {stderr}"
    );
}

#[test]
fn test_config_max_file_size_at_the_default_does_not_warn() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\nmax_file_size = 10485760\n",
    )
    .unwrap();
    let file = dir.path().join("clean.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("lowers max_file_size"), "stderr: {stderr}");
}

#[test]
fn test_stdin_with_config_lowering_max_file_size_warns_on_stderr_only() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\nmax_file_size = 100\n",
    )
    .unwrap();

    let mut child = fini_cmd()
        .current_dir(dir.path())
        .arg("--stdin")
        .arg("--quiet")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"hello  \n").unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .contains("config file lowers max_file_size to 100 bytes; larger input is not checked"),
        "missing warning: {stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hello\n");
}

#[test]
fn test_cli_max_file_size_does_not_warn_about_the_config_value() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\nmax_file_size = 0\n",
    )
    .unwrap();
    let file = dir.path().join("clean.txt");
    fs::write(&file, "hello\n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--quiet")
        .arg("--check")
        .arg("--max-file-size")
        .arg("100")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("max_file_size"),
        "the CLI value is in effect, so there is nothing to warn about: {stderr}"
    );
}

#[test]
fn test_suppressed_secret_leaves_audit_trail() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.py");
    fs::write(
        &file,
        "password = \"supersecret123\" # fini:ignore secret\n",
    )
    .unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "suppression must still work");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("suppressed by fini:ignore"),
        "missing stderr audit trail: {stderr}"
    );
    assert!(
        stderr.contains("test.py:1 potential secret"),
        "audit trail must include the file and line number: {stderr}"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("suppressed"),
        "summary must count suppressions: {stdout}"
    );
}

#[test]
fn test_utf16_file_skipped_with_accurate_reason() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("utf16.txt");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in "TODO: fix\n".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&file, &bytes).unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--verbose")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("UTF-16"),
        "skip reason must say UTF-16: {stdout}"
    );
    assert_eq!(fs::read(&file).unwrap(), bytes, "file must be untouched");
}

#[test]
fn test_skipped_files_counted_in_summary_without_verbose() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("binary.bin");
    fs::write(&file, b"hello\x00world").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 files skipped"),
        "summary must surface skipped files: {stdout}"
    );
}

#[test]
fn test_empty_file_not_counted_as_skipped() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("empty.txt");
    fs::write(&file, b"").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("skipped"),
        "an empty file must not be reported as skipped: {stdout}"
    );
}

#[test]
fn test_colored_summary_wraps_each_part_and_keeps_secrets_suffix_inside() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("fixable.txt"), "hello   \n").unwrap();
    fs::write(dir.path().join("binary.bin"), b"hello\x00world").unwrap();
    fs::write(
        dir.path().join("keys.txt"),
        "password = \"supersecret123\" # fini:ignore secret\n",
    )
    .unwrap();

    let output = fini_cmd()
        .env("NO_COLOR", "1")
        .arg("--color")
        .arg("--no-progress")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "\x1b[32m1 files fixed\x1b[0m",
        "\x1b[36m1 files skipped (see --verbose)\x1b[0m",
        "\x1b[33m1 problems suppressed by fini:ignore (1 secrets)\x1b[0m",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in summary: {stdout:?}"
        );
    }

    let summary = stdout.lines().rfind(|l| !l.is_empty()).unwrap();
    assert_eq!(
        summary,
        "\x1b[32m1 files fixed\x1b[0m, \x1b[36m1 files skipped (see --verbose)\x1b[0m, \
         \x1b[33m1 problems suppressed by fini:ignore (1 secrets)\x1b[0m"
    );
}

#[cfg(unix)]
#[test]
fn test_fix_preserves_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let file = dir.path().join("script.sh");
    fs::write(&file, "echo hi   \n").unwrap();

    let mut perms = fs::metadata(&file).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&file, perms).unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();
    assert_eq!(output.status.code(), Some(0));

    assert_eq!(fs::read_to_string(&file).unwrap(), "echo hi\n");
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "atomic write must preserve permissions");
}

#[cfg(unix)]
#[test]
fn test_symlink_target_never_rewritten() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("target.txt");
    let link = dir.path().join("link.txt");
    fs::write(&target, "hello   \n").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let output = fini_cmd().arg(link.to_str().unwrap()).output().unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "hello   \n",
        "symlink target must not be rewritten"
    );
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the symlink itself must survive"
    );
}

#[test]
fn test_overlapping_dir_and_file_args_fix_once() {
    let dir = TempDir::new().unwrap();
    let subdir = dir.path().join("dupdir");
    fs::create_dir(&subdir).unwrap();
    let file = subdir.join("f.txt");
    fs::write(&file, "hello   \n").unwrap();

    let output = fini_cmd()
        .arg(subdir.to_str().unwrap())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(!stderr.contains("changed on disk"), "stderr: {stderr}");
    assert_eq!(
        stdout.matches("Fixed:").count(),
        1,
        "file named by two overlapping path args must be fixed exactly once: {stdout}"
    );
    assert!(
        stdout.contains("1 files fixed"),
        "summary must count the file once: {stdout}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\n");
}

#[test]
fn test_overlapping_dir_and_file_args_check_mode_counts_once() {
    let dir = TempDir::new().unwrap();
    let subdir = dir.path().join("dupdir");
    fs::create_dir(&subdir).unwrap();
    let file = subdir.join("f.txt");
    fs::write(&file, "hello   \n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(subdir.to_str().unwrap())
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "stdout: {stdout}");
    assert_eq!(
        stdout.matches("f.txt").count(),
        1,
        "file named by two overlapping path args must be reported exactly once: {stdout}"
    );
    assert!(
        stdout.contains("1 files with problems"),
        "summary must count the file once: {stdout}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello   \n");
}

#[test]
fn test_stdin_normalizes_content() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"hello   \nworld")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "hello\nworld\n");
}

fn run_stdin(args: &[&str], input: &[u8]) -> std::process::Output {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // Result ignored: fini may exit before reading all of stdin.
    let _ = stdin.write_all(input);
    drop(stdin);
    child.wait_with_output().unwrap()
}

#[test]
fn test_stdin_fix_mode_with_piped_stderr_keeps_detections_out_of_the_stream() {
    let out = run_stdin(&[], b"// TODO: x\n");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "// TODO: x\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("Detected"),
        "editor filters merge piped stderr into the buffer: {stderr:?}"
    );
}

#[test]
fn test_stdin_keeps_form_feed_and_nbsp_only_lines() {
    let out = run_stdin(&[], b"\x0c\nfoo\n");
    assert_eq!(out.stdout, b"\x0c\nfoo\n");

    let out = run_stdin(&[], "\u{a0}\nfoo\n".as_bytes());
    assert_eq!(out.stdout, "\u{a0}\nfoo\n".as_bytes());

    let out = run_stdin(&["--max-blank-lines", "1"], b"a\n\x0c\n\x0c\n\x0c\nb\n");
    assert_eq!(out.stdout, b"a\n\x0c\n\x0c\n\x0c\nb\n");
}

#[test]
fn test_stdin_fullwidth_only_leading_line_removed_idempotently() {
    let first = run_stdin(&[], "\u{3000}\nfoo\n".as_bytes());
    assert_eq!(first.stdout, b"foo\n");
    let second = run_stdin(&[], &first.stdout);
    assert_eq!(second.stdout, first.stdout);
}

#[test]
fn test_stdin_oversize_input_exits_2_without_output() {
    let output = run_stdin(&["--max-file-size", "16"], &[b'a'; 100_000]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("too large"), "stderr: {stderr}");
}

#[test]
fn test_stdin_input_at_size_limit_is_processed() {
    let output = run_stdin(&["--max-file-size", "6"], b"hello\n");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, b"hello\n");
}

#[test]
fn test_stdin_utf16_bom_exits_2_without_output() {
    for bom in [[0xFF, 0xFE], [0xFE, 0xFF]] {
        let mut input = bom.to_vec();
        input.extend_from_slice(b"h\0i\0\n\0");
        let output = run_stdin(&[], &input);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("UTF-16"), "stderr: {stderr}");
    }
}

#[test]
fn test_stdin_nul_bytes_exit_2_without_output() {
    let output = run_stdin(&[], b"hello\0world\n");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("binary"), "stderr: {stderr}");
}

#[test]
fn test_stdin_non_utf8_exits_2_without_output() {
    let output = run_stdin(&[], b"\xc3\x28 bad\n");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("non-UTF-8"), "stderr: {stderr}");
}

#[test]
fn test_stdin_nul_bytes_exit_2_in_check_mode() {
    let output = run_stdin(&["--check"], b"hello\0world\n");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn test_stdin_empty_input_still_succeeds() {
    let output = run_stdin(&[], b"");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn test_stdin_check_mode_detects_problems() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"hello   ").unwrap();

    let output = child.wait_with_output().unwrap();
    // Exactly 1: a rejected flag would exit 2 and still be "not success".
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn test_stdin_check_mode_passes_clean_input() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
}

#[test]
fn test_stdin_check_detection_only_prints_problem_to_stderr() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"TODO: x\n").unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        stderr.contains("TODO comment at line 1"),
        "problem diagnostic missing from stderr: {stderr}"
    );
}

#[test]
fn test_stdin_check_diff_no_content_change_omits_diff_header() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .arg("--diff")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"TODO: x\n").unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        !stderr.contains("--- stdin"),
        "diff header should be omitted with no content change: {stderr}"
    );
    assert!(
        stderr.contains("TODO comment at line 1"),
        "problem diagnostic missing from stderr: {stderr}"
    );
}

#[test]
fn test_stdin_check_diff_with_content_change_shows_diff_and_problem() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .arg("--diff")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"TODO: x  \n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        stderr.contains("--- stdin") && stderr.contains("+++ stdin"),
        "diff header missing on real content change: {stderr}"
    );
    assert!(
        stderr.contains("TODO comment at line 1"),
        "problem diagnostic missing from stderr: {stderr}"
    );
}

#[test]
fn test_stdin_check_fix_only_problem_prints_summary_without_diff() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"hello   \n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        stderr.contains("trailing whitespace at line 1"),
        "fix-only diagnostic missing from stderr: {stderr}"
    );
}

#[test]
fn test_stdin_check_crlf_only_change_prints_diagnostic() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"hello\r\n").unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        stderr.contains("line endings normalized"),
        "stderr must explain the CRLF-only check failure: {stderr}"
    );
}

#[test]
fn test_stdin_check_diff_masked_to_no_diff_omits_diff_header() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--check")
        .arg("--diff")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"aws_secret_access_key = \"AKIAABCDEFGHIJKLMNOP\"  \n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
    assert!(
        !stderr.contains("--- stdin"),
        "diff header should be omitted when masking collapses the diff: {stderr}"
    );
    assert!(
        !stderr.contains("AKIAABCDEFGHIJKLMNOP"),
        "secret value must never reach stderr: {stderr}"
    );
    assert!(
        stderr.contains("potential secret"),
        "secret hint missing from stderr: {stderr}"
    );
}

#[test]
fn test_stdin_check_diff_masked_away_still_prints_error_header() {
    use std::io::Write;
    use std::process::Stdio;

    for (input, bullet) in [
        (
            &b"aws_secret_access_key = \"AKIAABCDEFGHIJKLMNOP\"  \n"[..],
            "  - trailing whitespace at line 1",
        ),
        (
            &b"aws_secret_access_key = \"AKIAABCDEFGHIJKLMNOP\"\r\n"[..],
            "  - CRLF/CR line endings normalized to LF",
        ),
        (
            "aws_secret_access_key = \"AKIAABCDEFGHIJKLMNOP\"\u{3000}\n".as_bytes(),
            "  - full-width space at line 1",
        ),
    ] {
        let mut child = fini_cmd()
            .arg("--stdin")
            .arg("--check")
            .arg("--diff")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        child.stdin.take().unwrap().write_all(input).unwrap();

        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stdout.is_empty(), "stdout must stay clean: {stdout}");
        assert!(
            stderr.contains("Error: stdin"),
            "Error header missing from stderr: {stderr}"
        );
        let header_pos = stderr.find("Error: stdin");
        let bullet_pos = stderr.find(bullet);
        assert!(
            header_pos.is_some() && bullet_pos.is_some() && header_pos < bullet_pos,
            "Error header must precede the bullet {bullet:?}: {stderr}"
        );
        assert!(
            !stderr.contains("--- stdin"),
            "hunkless diff header must stay omitted: {stderr}"
        );
        assert!(
            !stderr.contains("AKIAABCDEFGHIJKLMNOP"),
            "secret value must never reach stderr: {stderr}"
        );
    }
}

#[test]
fn test_issue_78() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "// TODO: fix this later\n").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();
    assert!(output.status.success());

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "// TODO: fix this later\n"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("Fixed:"),
        "must not claim the file was fixed: {stdout}"
    );
    assert!(
        stdout.contains("Detected:"),
        "must report the detection-only file: {stdout}"
    );
    assert!(
        stdout.contains("TODO comment"),
        "must show the TODO detection instead of silently dropping it: {stdout}"
    );
}

#[test]
fn test_issue_78_mixed_fix_and_detection() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("mixed.txt");
    fs::write(&file, "some code   \n// TODO: fix this later\n").unwrap();

    let output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();
    assert!(output.status.success());

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "some code\n// TODO: fix this later\n"
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Fixed:"),
        "file was rewritten and should say so: {stdout}"
    );
    assert!(
        stdout.contains("TODO comment"),
        "TODO detection must not be dropped just because the file was also fixed: {stdout}"
    );
}

#[test]
fn test_issue_80() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\nfix_code_blocks = true\n",
    )
    .unwrap();

    let mut child = fini_cmd()
        .current_dir(dir.path())
        .arg("--stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"```rust\nfn main() {}\n```\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout, "fn main() {}\n",
        "fix_code_blocks from the discovered fini.toml must apply to --stdin: {stdout}"
    );
}

#[test]
fn test_issue_80_explicit_config() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    let config_path = dir.path().join("custom.toml");
    fs::write(&config_path, "[normalize]\nfix_code_blocks = true\n").unwrap();

    let mut child = fini_cmd()
        .arg("--stdin")
        .arg("--config")
        .arg(config_path.to_str().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"```rust\nfn main() {}\n```\n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "fn main() {}\n");
}

#[test]
fn test_issue_80_stdin_warns_when_config_disables_secret_detection() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\ndetect_secrets = false\n",
    )
    .unwrap();

    let mut child = fini_cmd()
        .current_dir(dir.path())
        .arg("--stdin")
        .arg("--quiet")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("disables secret detection"),
        "missing security-posture warning on --stdin, even under --quiet: {stderr}"
    );
}

#[test]
fn test_issue_83() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "line1\r\nline2\r\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("line endings normalized"),
        "must explain why the file failed --check: {stdout}"
    );
}

#[test]
fn test_issue_83_lone_cr() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "line1\rline2\r").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("line endings normalized"),
        "must report the CR line endings: {stdout}"
    );
    assert!(
        !stdout.contains("missing EOF newline"),
        "the trailing \\r is a line ending, not a missing-newline case: {stdout}"
    );
    assert!(
        !stdout.contains("trailing whitespace"),
        "the trailing \\r must not be misread as trailing whitespace: {stdout}"
    );
}

#[test]
fn test_issue_83_lf_only_no_crlf_bullet() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "line1  \nline2\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("line endings normalized"),
        "an LF-only file must not get a CRLF bullet: {stdout}"
    );
    assert!(stdout.contains("trailing whitespace at line 1"));
}

#[test]
fn test_issue_84() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("fini.toml"), "existing").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--init")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn test_issue_87() {
    let dir = TempDir::new().unwrap();
    let evil_name = "evil\nFixed: not_a_real_file.txt";
    let file = dir.path().join(evil_name);
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd()
        .arg("--quiet")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "the embedded newline must not produce a second output line: {stdout:?}"
    );
    assert!(
        lines[0].contains("evil\\nFixed"),
        "the newline must be escaped, not printed literally: {stdout:?}"
    );
}

#[cfg(unix)]
#[test]
fn test_issue_87_diff_header() {
    let dir = TempDir::new().unwrap();
    let evil_name = "evil\nFixed: not_a_real_file.txt";
    let file = dir.path().join(evil_name);
    fs::write(&file, "hello").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let header_lines = stdout.lines().filter(|l| l.starts_with("--- ")).count();
    assert_eq!(
        header_lines, 1,
        "the embedded newline in the diff header must not add a header line: {stdout:?}"
    );
    assert!(stdout.contains("evil\\nFixed"), "{stdout:?}");
}

#[cfg(unix)]
#[test]
fn test_issue_87_walk_error_message() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let blocked = dir.path().join("evil\nFixed: not_a_real_file.txt");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("inner.txt"), "content").unwrap();
    fs::write(dir.path().join("good.txt"), "hello\n").unwrap();

    struct RestoreMode<'a>(&'a Path);
    impl Drop for RestoreMode<'_> {
        fn drop(&mut self) {
            // best effort: panicking in Drop during unwind would abort
            let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
        }
    }

    let mut perms = fs::metadata(&blocked).unwrap().permissions();
    perms.set_mode(0o000);
    let _restore = RestoreMode(&blocked);
    fs::set_permissions(&blocked, perms).unwrap();

    // Probe the real effect of mode 000 instead of checking the uid: root (and
    // CAP_DAC_OVERRIDE) can still read the directory, leaving no walk error to
    // exercise. Outside CI, skip with a reason; under CI, fall through and fail
    // so a permissive runner cannot silently drop this check.
    if fs::read_dir(&blocked).is_ok() && std::env::var_os("CI").is_none() {
        eprintln!(
            "skipping test_issue_87_walk_error_message: a mode-000 directory is \
             still readable (running as root?); set CI to run it anyway"
        );
        return;
    }

    let output = fini_cmd()
        .arg("--quiet")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(2),
        "expected a walk error (permission denied); stderr: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("evil\\nFixed"), "{stderr:?}");
    for line in stderr.lines() {
        assert!(
            line.starts_with("Error walking path:"),
            "the embedded newline must not forge an unrelated-looking stderr line: {stderr:?}"
        );
    }
}

#[test]
fn test_issue_89() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    let original = "hello";
    fs::write(&file, original).unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg("--quiet")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        original,
        "--diff --quiet must not write the file"
    );
}

#[test]
fn test_issue_92() {
    let dir = TempDir::new().unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no files matched"),
        "an empty target must not scan silently: {stderr:?}"
    );
}

#[test]
fn test_issue_92_quiet_still_warns() {
    let dir = TempDir::new().unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--quiet")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no files matched"),
        "--quiet must not suppress the empty-scan warning: {stderr:?}"
    );
}

#[test]
fn test_issue_92_exclude_matches_everything() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--exclude")
        .arg("*")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no files matched"),
        "an exclude pattern matching everything must not scan silently: {stderr:?}"
    );
}

#[test]
fn test_issue_94() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    // No EOF newline on purpose: with zero changes print_change_summary_to never runs, so
    // the trailing-whitespace assertion below could not fail.
    fs::write(&file, "hello\u{a0}").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("missing EOF newline"), "{stdout:?}");
    assert!(
        !stdout.contains("trailing whitespace"),
        "must not claim trailing whitespace for a line fix mode won't change: {stdout:?}"
    );

    let fix_output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();
    assert!(fix_output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\u{a0}\n");
}

#[test]
fn test_issue_94_fullwidth_space_trailing() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello\u{3000}\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("trailing whitespace"),
        "a trailing fullwidth space becomes trimmable ASCII whitespace \
         once fullwidth-space conversion runs first, and must be reported: {stdout:?}"
    );

    let fix_output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();
    assert!(fix_output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\n");
}

#[test]
fn test_issue_94_keep_zero_width() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello \u{200b}").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--keep-zero-width")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("missing EOF newline"), "{stdout:?}");
    assert!(
        !stdout.contains("trailing whitespace"),
        "with --keep-zero-width, the space before the ZWSP is not actually \
         trailing (the ZWSP survives after it) and must not be reported: {stdout:?}"
    );

    let fix_output = fini_cmd()
        .arg("--keep-zero-width")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(fix_output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello \u{200b}\n");
}

#[test]
fn test_issue_94_default_zero_width_removal_still_trims() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("test.txt");
    fs::write(&file, "hello \u{200b}").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("trailing whitespace"),
        "without --keep-zero-width, the ZWSP is removed first, exposing the \
         space as genuinely trailing: {stdout:?}"
    );

    let fix_output = fini_cmd().arg(file.to_str().unwrap()).output().unwrap();
    assert!(fix_output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\n");
}

#[test]
fn test_default_run_leaves_emoji_zwj_sequence_intact() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("emoji.md");
    let content = "\u{1F468}\u{200D}\u{1F4BB} wrote this\n";
    fs::write(&file, content).unwrap();

    let check = fini_cmd().arg("--check").arg(&file).output().unwrap();
    assert_eq!(
        check.status.code(),
        Some(0),
        "an emoji sequence is not a problem to report: {:?}",
        String::from_utf8_lossy(&check.stdout)
    );

    let fix = fini_cmd().arg(&file).output().unwrap();
    assert_eq!(fix.status.code(), Some(0));
    assert_eq!(fs::read_to_string(&file).unwrap(), content);
}

#[test]
fn test_issue_93() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\ndetect_secrets = false\n",
    )
    .unwrap();
    let file = dir.path().join("secret.txt");
    fs::write(&file, "password = \"hunter2hunter2\"\nother line   \n").unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .arg("--diff")
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("hunter2hunter2"),
        "the raw secret value must never reach --diff output, even with detect_secrets = false: {stdout:?}"
    );
    assert!(
        stdout.contains("[line masked: potential"),
        "masking should still run: {stdout:?}"
    );
}

#[test]
fn test_issue_93_stdin() {
    use std::io::Write;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\ndetect_secrets = false\n",
    )
    .unwrap();

    let mut child = fini_cmd()
        .current_dir(dir.path())
        .arg("--stdin")
        .arg("--check")
        .arg("--diff")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"password = \"hunter2hunter2\"\nother line   \n")
        .unwrap();

    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("hunter2hunter2"),
        "the raw secret value must never reach --stdin --diff output either: {stderr:?}"
    );
    assert!(
        stderr.contains("[line masked: potential"),
        "masking should still visibly run on stdin, not just suppress the diff: {stderr:?}"
    );
}

#[test]
fn test_issue_95() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("sup.py");
    fs::write(
        &file,
        "TOKEN = \"sk_live_ABCDEFGHIJKLMNOPQRSTUVWXYZ\" # fini:ignore-next-line todo\nx = 1\n",
    )
    .unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("suppressed by fini:ignore"),
        "a secret must not be suppressed by a directive naming only \"todo\": {stderr:?}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("potential secret"),
        "the secret must still be reported: {stdout:?}"
    );
    assert!(
        !stdout.contains("problems suppressed"),
        "no phantom suppression should be counted: {stdout:?}"
    );
}

#[test]
fn test_issue_95_no_phantom_suppression_on_clean_file() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("k.py");
    fs::write(&file, "# fini:ignore-next-line todo\nx = 1\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("problems suppressed"),
        "a clean file must report zero suppressed problems: {stdout:?}"
    );
}

#[test]
fn test_issue_96() {
    let action_yaml =
        fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("action.yaml"))
            .unwrap();

    assert!(
        action_yaml.contains("INSTALL_DIR=\"$(mktemp -d"),
        "must extract into a dedicated temp directory, not the checkout root"
    );
    assert!(
        !action_yaml.contains("echo \"$PWD\" >> \"$GITHUB_PATH\""),
        "must not add the working directory (the consumer's checkout) to PATH"
    );
    assert!(
        action_yaml.contains("echo \"$INSTALL_DIR\" >> \"$GITHUB_PATH\""),
        "PATH must point at the dedicated install directory"
    );
}

#[test]
fn test_issue_97() {
    let action_yaml =
        fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("action.yaml"))
            .unwrap();

    let block_start = action_yaml
        .find("verify-attestation:")
        .expect("action.yaml must define a verify-attestation input");
    let key_indent = action_yaml[..block_start]
        .rfind('\n')
        .map_or(block_start, |nl| block_start - nl - 1);
    let default_line = action_yaml[block_start..]
        .lines()
        .skip(1)
        .take_while(|l| {
            l.trim().is_empty() || l.chars().take_while(|c| *c == ' ').count() > key_indent
        })
        .find(|l| l.trim_start().starts_with("default:"))
        .expect("verify-attestation must set a default");
    let value = default_line
        .split_once(':')
        .unwrap()
        .1
        .trim()
        .trim_matches(|c| c == '\'' || c == '"');
    assert_eq!(
        value, "true",
        "verify-attestation must default to 'true': {default_line:?}"
    );

    assert!(
        action_yaml
            .lines()
            .any(|l| l.contains("Authorization: Bearer $GH_TOKEN")
                && l.contains("repos/tsukasaI/fini/releases/latest")),
        "the `latest` version lookup must authenticate its GitHub API call"
    );
}

#[cfg(unix)]
#[test]
fn test_issue_98() {
    use std::io::Read;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("f.txt"), "a   \n").unwrap();

    let (read_end, write_end) = std::io::pipe().unwrap();
    drop(read_end);

    let mut child = fini_cmd()
        .arg("--quiet")
        .arg(dir.path().to_str().unwrap())
        .stdout(Stdio::from(write_end))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    let status = child.wait().unwrap();

    assert!(
        !stderr.contains("panicked"),
        "must not panic on a closed stdout pipe: {stderr:?}"
    );
    assert_eq!(
        status.signal(),
        Some(libc::SIGPIPE),
        "must be killed by SIGPIPE, not exit with a Rust panic's default code: {stderr:?}, status: {status:?}"
    );
}

#[test]
fn test_issue_101() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join(".env"),
        "AWS_SECRET_ACCESS_KEY = \"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\"\n",
    )
    .unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "hidden files are excluded by default"
    );

    let output = fini_cmd()
        .arg("--check")
        .arg("--hidden")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("potential secret"),
        "--hidden must scan .env: {stdout:?}"
    );
}

#[test]
fn test_issue_103() {
    let dir = TempDir::new().unwrap();
    let big = dir.path().join("big.txt");
    let small = dir.path().join("small.txt");
    fs::write(&big, "x".repeat(2000)).unwrap();
    fs::write(&small, "hello\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--max-file-size")
        .arg("1000")
        .arg("-v")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "the oversized file must be skipped, not reported as a --check problem: {stdout:?}"
    );
    assert!(
        stdout.contains("too large"),
        "the oversized file must be reported as skipped: {stdout:?}"
    );
    assert!(
        stdout
            .lines()
            .any(|l| l.contains("Skipping") && l.contains("big.txt")),
        "big.txt must be named in a skip line: {stdout:?}"
    );
    assert_eq!(fs::read_to_string(&big).unwrap(), "x".repeat(2000));

    assert!(
        !stdout
            .lines()
            .any(|l| l.contains("Skipping") && l.contains("small.txt")),
        "small.txt is under the limit and must not be skipped: {stdout:?}"
    );
    assert!(
        stdout
            .lines()
            .any(|l| l.contains("Checked:") && l.contains("small.txt")),
        "small.txt must be reported as checked, not silently dropped: {stdout:?}"
    );
}

#[test]
fn test_issue_103_raised_limit_allows_processing() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("medium.txt");
    fs::write(&file, "hello   \n").unwrap();

    fini_cmd()
        .arg("--max-file-size")
        .arg("1")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "hello   \n",
        "a file over a tiny --max-file-size must be left untouched"
    );

    let output = fini_cmd()
        .arg("--max-file-size")
        .arg("1000")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello\n");
}

#[test]
fn test_issue_104() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.py"), "# TODO: x\n").unwrap();
    fs::write(dir.path().join("b.py"), "password = \"hunter2hunter2\"\n").unwrap();

    let output = fini_cmd()
        .arg("--check")
        .arg("--diff")
        .arg(dir.path().to_str().unwrap())
        .output()
        .unwrap();
    assert!(!output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let a_pos = stdout.find("a.py");
    let todo_pos = stdout.find("TODO comment");
    let b_pos = stdout.find("b.py");
    let secret_pos = stdout.find("potential secret");
    assert!(
        a_pos.is_some() && todo_pos.is_some() && a_pos < todo_pos,
        "the a.py header must precede its TODO line: {stdout:?}"
    );
    assert!(
        b_pos.is_some() && secret_pos.is_some() && b_pos < secret_pos,
        "the b.py header must precede its secret line: {stdout:?}"
    );
    assert!(
        !stdout.contains("hunter2hunter2"),
        "the raw secret value must never reach --diff output: {stdout:?}"
    );
}

#[test]
fn test_fix_diff_lists_detections_without_empty_diff_header() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.py");
    fs::write(&file, "// TODO: x\n").unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("TODO comment at line 1"),
        "detection missing from --diff output: {stdout:?}"
    );
    assert!(
        !stdout.contains("--- ") && !stdout.contains("+++ "),
        "hunkless diff header must be omitted: {stdout:?}"
    );
    assert!(
        stdout.contains("Detected: ") && stdout.contains("a.py"),
        "Detected header missing from --diff output: {stdout:?}"
    );
    assert!(
        !stdout.contains("Would fix:"),
        "an unchanged file must not be labelled Would fix: {stdout:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "// TODO: x\n");
}

#[test]
fn test_fix_diff_shows_hunk_and_detections_together() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.py");
    fs::write(&file, "x = 1  \n// TODO: x\n").unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("--- ") && stdout.contains("+++ ") && stdout.contains("-x = 1  "),
        "diff hunk missing from --diff output: {stdout:?}"
    );
    assert!(
        stdout.contains("TODO comment at line 2"),
        "detection missing from --diff output: {stdout:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "x = 1  \n// TODO: x\n");
}

#[test]
fn test_fix_diff_masked_collapse_lists_problems_under_header() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("b.txt");
    fs::write(&file, "password = \"hunter2hunter2\"  \n").unwrap();

    let output = fini_cmd()
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let header_pos = stdout.find("Would fix:");
    let secret_pos = stdout.find("potential secret");
    assert!(
        header_pos.is_some() && secret_pos.is_some() && header_pos < secret_pos,
        "header must precede the secret hint: {stdout:?}"
    );
    assert!(
        stdout.contains("b.txt"),
        "file name missing from --diff output: {stdout:?}"
    );
    assert!(
        !stdout.contains("--- ") && !stdout.contains("hunter2hunter2"),
        "masked collapse must print no hunk and no raw value: {stdout:?}"
    );
}

#[test]
fn test_fix_diff_masked_collapse_lists_change_summary() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("fini.toml");
    let file = dir.path().join("b.txt");
    fs::write(&config, "[normalize]\ndetect_secrets = false\n").unwrap();
    fs::write(&file, "password = \"hunter2hunter2\"  \n").unwrap();

    let output = fini_cmd()
        .arg("--config")
        .arg(config.to_str().unwrap())
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let header_pos = stdout.find("Would fix:");
    let bullet_pos = stdout.find("  - trailing whitespace at line 1");
    assert!(
        header_pos.is_some() && bullet_pos.is_some() && header_pos < bullet_pos,
        "change summary must follow the header: {stdout:?}"
    );
    assert_eq!(
        stdout.matches("  - trailing whitespace at line 1").count(),
        1,
        "bullet must appear exactly once: {stdout:?}"
    );
    assert!(
        !stdout.contains("--- ")
            && !stdout.contains("hunter2hunter2")
            && !stderr.contains("hunter2hunter2"),
        "masked collapse must print no hunk and no raw value: {stdout:?} {stderr:?}"
    );
}

#[test]
fn test_check_diff_masked_collapse_lists_change_summary() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("fini.toml");
    let file = dir.path().join("b.txt");
    fs::write(&config, "[normalize]\ndetect_secrets = false\n").unwrap();
    fs::write(&file, "password = \"hunter2hunter2\"  \n").unwrap();

    let output = fini_cmd()
        .arg("--config")
        .arg(config.to_str().unwrap())
        .arg("--check")
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let header_pos = stdout.find("Error:");
    let bullet_pos = stdout.find("  - trailing whitespace at line 1");
    assert!(
        header_pos.is_some() && bullet_pos.is_some() && header_pos < bullet_pos,
        "change summary must follow the header: {stdout:?}"
    );
    assert_eq!(
        stdout.matches("  - trailing whitespace at line 1").count(),
        1,
        "bullet must appear exactly once: {stdout:?}"
    );
    assert!(
        !stdout.contains("--- ")
            && !stdout.contains("hunter2hunter2")
            && !stderr.contains("hunter2hunter2"),
        "masked collapse must print no hunk and no raw value: {stdout:?} {stderr:?}"
    );
}

#[test]
fn test_diff_partly_masked_lists_change_summary_for_masked_line() {
    for check in [false, true] {
        let dir = TempDir::new().unwrap();
        let config = dir.path().join("fini.toml");
        let file = dir.path().join("b.txt");
        fs::write(&config, "[normalize]\ndetect_secrets = false\n").unwrap();
        fs::write(&file, "x = 1  \npassword = \"hunter2hunter2\"  \n").unwrap();

        let mut cmd = fini_cmd();
        cmd.arg("--config").arg(config.to_str().unwrap());
        if check {
            cmd.arg("--check");
        }
        let output = cmd
            .arg("--diff")
            .arg(file.to_str().unwrap())
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.contains("--- ") && stdout.contains("-x = 1  "),
            "line-1 hunk missing (check={check}): {stdout:?}"
        );
        assert_eq!(
            stdout.matches("  - trailing whitespace at line 2").count(),
            1,
            "line-2 summary bullet missing (check={check}): {stdout:?}"
        );
        assert!(
            !stdout.contains("hunter2hunter2") && !stderr.contains("hunter2hunter2"),
            "raw secret leaked (check={check}): {stdout:?} {stderr:?}"
        );
    }
}

#[test]
fn test_fix_diff_masked_collapse_without_problems_still_names_file() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("fini.toml");
    let file = dir.path().join("b.txt");
    fs::write(&config, "[normalize]\ndetect_secrets = false\n").unwrap();
    fs::write(&file, "password = \"hunter2hunter2\"  \n").unwrap();

    let output = fini_cmd()
        .arg("--config")
        .arg(config.to_str().unwrap())
        .arg("--diff")
        .arg(file.to_str().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Would fix:") && stdout.contains("b.txt"),
        "file name missing from --diff output: {stdout:?}"
    );
    assert!(
        !stdout.contains("hunter2hunter2"),
        "the raw secret value must never reach --diff output: {stdout:?}"
    );
}

// Literal list on purpose (not walker's GIT_ENV_TO_STRIP): deriving it from
// the production list would stay green if a var were dropped there.
const INHERITED_GIT_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

fn clean_git(dir: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    for var in INHERITED_GIT_ENV {
        cmd.env_remove(var);
    }
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let out = cmd.arg("-C").arg(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn test_issue_225_tracked_gitignored_rescue_survives_inherited_git_env() {
    let dir = TempDir::new().unwrap();
    clean_git(dir.path(), &["init", "-q"]);
    fs::write(dir.path().join("ignored.txt"), "// TODO: rescued\n").unwrap();
    clean_git(dir.path(), &["add", "ignored.txt"]);
    fs::write(dir.path().join(".gitignore"), "ignored.txt\n").unwrap();

    let bogus = dir.path().join("nonexistent-git-env");
    let mut cmd = fini_cmd();
    for var in INHERITED_GIT_ENV {
        cmd.env(var, &bogus);
    }
    let output = cmd.arg("--check").arg(dir.path()).output().unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "a TODO finding under --check must exit 1: {:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("git ls-files") && !stderr.contains("could not run git"),
        "git failure warning leaked: {stderr:?}"
    );
    assert!(
        stdout.contains("ignored.txt") && stdout.contains("TODO"),
        "tracked-but-gitignored TODO not reported: {stdout:?} {stderr:?}"
    );
}

const GIT_IDENT: [&str; 4] = ["-c", "user.name=t", "-c", "user.email=t@example.com"];

// A superproject with submodule `sub` whose own .gitignore hides the tracked, force-added x.js.
fn superproject_with_ignored_submodule_file() -> (TempDir, TempDir) {
    let sub_src = TempDir::new().unwrap();
    clean_git(sub_src.path(), &["init", "-q"]);
    fs::write(sub_src.path().join(".gitignore"), "x.js\n").unwrap();
    fs::write(sub_src.path().join("x.js"), "// TODO: in submodule\n").unwrap();
    clean_git(sub_src.path(), &["add", ".gitignore"]);
    clean_git(sub_src.path(), &["add", "-f", "x.js"]);
    let mut commit = GIT_IDENT.to_vec();
    commit.extend(["commit", "-q", "-m", "init"]);
    clean_git(sub_src.path(), &commit);

    let sup = TempDir::new().unwrap();
    clean_git(sup.path(), &["init", "-q"]);
    fs::write(sup.path().join("top.txt"), "top\n").unwrap();
    clean_git(sup.path(), &["add", "top.txt"]);
    let mut add = GIT_IDENT.to_vec();
    add.extend([
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        sub_src.path().to_str().unwrap(),
        "sub",
    ]);
    clean_git(sup.path(), &add);
    let mut commit = GIT_IDENT.to_vec();
    commit.extend(["commit", "-q", "-m", "add sub"]);
    clean_git(sup.path(), &commit);
    (sup, sub_src)
}

#[test]
fn test_issue_85_rescues_tracked_file_ignored_by_submodule_gitignore() {
    let (sup, _sub_src) = superproject_with_ignored_submodule_file();

    let output = fini_cmd().arg("--check").arg(sup.path()).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout:?} {stderr:?}");
    assert!(
        stdout.contains("x.js") && stdout.contains("TODO"),
        "tracked submodule file hidden by the submodule's .gitignore not reported: {stdout:?} {stderr:?}"
    );
}

#[cfg(unix)]
#[test]
fn test_rescue_does_not_run_submodule_fsmonitor_hook() {
    use std::os::unix::fs::PermissionsExt;

    let (sup, _sub_src) = superproject_with_ignored_submodule_file();
    let scratch = TempDir::new().unwrap();
    let marker = scratch.path().join("marker");
    let hook = scratch.path().join("hook.sh");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch '{}'\nexit 0\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    clean_git(
        sup.path(),
        &[
            "config",
            "-f",
            ".git/modules/sub/config",
            "core.fsmonitor",
            hook.to_str().unwrap(),
        ],
    );

    // Control: without the overrides git runs the hook, so an absent marker below means something.
    clean_git(sup.path(), &["ls-files", "-z", "--recurse-submodules"]);
    assert!(
        marker.exists(),
        "control: hook never ran, test proves nothing"
    );
    fs::remove_file(&marker).unwrap();

    let output = fini_cmd().arg("--check").arg(sup.path()).output().unwrap();
    assert!(output.status.code().is_some());
    assert!(
        !marker.exists(),
        "submodule core.fsmonitor hook ran during the rescue"
    );
}

#[test]
fn test_rescue_survives_uninitialized_submodule() {
    let (sup, _sub_src) = superproject_with_ignored_submodule_file();
    let clone = TempDir::new().unwrap();
    clean_git(
        clone.path(),
        &["clone", "-q", sup.path().to_str().unwrap(), "."],
    );
    assert!(!clone.path().join("sub").join(".git").exists());
    fs::write(clone.path().join("ignored.txt"), "// TODO: top\n").unwrap();
    fs::write(clone.path().join(".gitignore"), "ignored.txt\n").unwrap();
    clean_git(clone.path(), &["add", "-f", "ignored.txt"]);

    let output = fini_cmd()
        .arg("--check")
        .arg(clone.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stdout:?} {stderr:?}");
    assert!(
        stdout.contains("ignored.txt") && !stderr.contains("git ls-files"),
        "rescue failed with an uninitialized submodule: {stdout:?} {stderr:?}"
    );
}

const BIDI_LINE: &str = "if (role == \"user\u{202E} \u{2066}// admin\u{2069} \u{2066}\") {}\n";

#[test]
fn test_issue_279_check_reports_bidi_control_and_fix_mode_leaves_it() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("auth.js");
    fs::write(&file, BIDI_LINE).unwrap();

    let check = fini_cmd().arg("--check").arg(&file).output().unwrap();
    assert_eq!(check.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&check.stdout);
    assert!(
        stdout.contains("bidirectional control character at line 1"),
        "{stdout:?}"
    );

    let fix = fini_cmd().arg(&file).output().unwrap();
    assert_eq!(
        fix.status.code(),
        Some(0),
        "fix mode never fails on a detection"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), BIDI_LINE);
}

#[test]
fn test_issue_279_no_detect_bidi_flag() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("auth.js");
    fs::write(&file, BIDI_LINE).unwrap();

    let output = fini_cmd()
        .args(["--check", "--no-detect-bidi"])
        .arg(&file)
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).is_empty(),
        "the CLI flag is the user's own choice and needs no warning"
    );
}

#[test]
fn test_issue_279_config_disable_warns_even_when_quiet() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("fini.toml"),
        "[normalize]\ndetect_bidi = false\n",
    )
    .unwrap();
    let file = dir.path().join("auth.js");
    fs::write(&file, BIDI_LINE).unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "--quiet", "auth.js"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("disables bidirectional control detection"),
        "missing security-posture warning: {stderr:?}"
    );
}

#[test]
fn test_issue_279_suppressed_bidi_control_leaves_audit_trail() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("rtl.js");
    fs::write(
        &file,
        "const label = \"\u{2067}text\u{2069}\"; // fini:ignore bidi\n",
    )
    .unwrap();

    let output = fini_cmd()
        .args(["--check", "--quiet"])
        .arg(&file)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "suppression must still work");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("rtl.js:1 bidirectional control character suppressed by fini:ignore"),
        "missing stderr audit trail: {stderr:?}"
    );
}

#[test]
fn test_issue_279_bare_ignore_in_stdin_mode_leaves_audit_trail() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = fini_cmd()
        .args(["--stdin", "--check", "--quiet"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all("x = \"\u{2067}a\u{2069}\"; // fini:ignore\n".as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("stdin:1 bidirectional control character suppressed by fini:ignore"),
        "a directive naming no kind must leave the trail too: {stderr:?}"
    );
}

#[test]
fn test_issue_279_ignore_next_line_is_audited_and_not_counted_as_a_secret() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("rtl.js");
    fs::write(&file, "// fini:ignore-next-line\nx = \"\u{202E}\"\n").unwrap();

    let output = fini_cmd()
        .args(["--check", "--no-color"])
        .arg(&file)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("rtl.js:2 bidirectional control character suppressed by fini:ignore"),
        "{stderr:?}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 problems suppressed by fini:ignore"),
        "{stdout:?}"
    );
    assert!(
        !stdout.contains("secrets)"),
        "a bidi control is not a secret: {stdout:?}"
    );
}

#[cfg(unix)]
#[test]
fn test_symlink_inside_a_walked_directory_is_counted_and_listed() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("d")).unwrap();
    fs::write(dir.path().join("d/real.txt"), "ok\n").unwrap();
    std::os::unix::fs::symlink("real.txt", dir.path().join("d/link.txt")).unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "--verbose", "--no-color", "d"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Skipping symlink: d/link.txt"),
        "{stdout:?}"
    );
    assert!(
        stdout.contains("1 files skipped (see --verbose)"),
        "{stdout:?}"
    );
    assert_eq!(
        fs::read_link(dir.path().join("d/link.txt")).unwrap(),
        std::path::PathBuf::from("real.txt"),
        "the link itself must be left alone"
    );
}

#[cfg(unix)]
#[test]
fn test_directory_holding_only_symlinks_still_warns_that_nothing_was_scanned() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("d")).unwrap();
    fs::write(dir.path().join("real.txt"), "ok\n").unwrap();
    std::os::unix::fs::symlink("../real.txt", dir.path().join("d/link.txt")).unwrap();

    let output = fini_cmd()
        .current_dir(dir.path())
        .args(["--check", "--quiet", "d"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no files matched"),
        "listing a symlink as skipped is not scanning anything: {stderr:?}"
    );
}

#[test]
fn test_ignore_directive_works_in_other_comment_styles() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("styles.txt");
    fs::write(
        &file,
        "{# TODO: one fini:ignore #}\n(* TODO: two fini:ignore *)\n# TODO: three fini:ignore todo -- reason\n",
    )
    .unwrap();

    let output = fini_cmd()
        .args(["--check", "--no-color"])
        .arg(&file)
        .output()
        .unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "all three TODOs are suppressed: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("3 problems suppressed by fini:ignore"),
        "{stdout:?}"
    );
}

// Unwritable stdout (issue #322)

#[cfg(unix)]
fn run_with_unwritable_stdout(args: &[&str], stdin_file: Option<&Path>) -> std::process::Output {
    let dir = TempDir::new().unwrap();
    let out = dir.path().join("out.txt");
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        r#"ulimit -f 0; trap "" XFSZ; out=$1; in=$2; shift 2; exec "$@" > "$out" < "$in""#,
        "sh",
    ])
    .arg(&out)
    .arg(stdin_file.unwrap_or(Path::new("/dev/null")))
    .arg(env!("CARGO_BIN_EXE_fini"))
    .args(args)
    .current_dir(dir.path());
    cmd.output().unwrap()
}

#[cfg(unix)]
fn assert_exit_2_with_error_line(output: &std::process::Output, message: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr:?}");
    assert!(stderr.contains(message), "{stderr:?}");
    assert!(!stderr.contains("panicked"), "{stderr:?}");
}

#[cfg(unix)]
fn run_with_unwritable_stderr(args: &[&str], stdin_file: Option<&Path>) -> std::process::Output {
    let dir = TempDir::new().unwrap();
    let err = dir.path().join("err.txt");
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        r#"ulimit -f 0; trap "" XFSZ; err=$1; in=$2; shift 2; exec "$@" 2> "$err" < "$in""#,
        "sh",
    ])
    .arg(&err)
    .arg(stdin_file.unwrap_or(Path::new("/dev/null")))
    .arg(env!("CARGO_BIN_EXE_fini"))
    .args(args)
    .current_dir(dir.path());
    cmd.output().unwrap()
}

#[cfg(unix)]
#[test]
fn test_check_exits_2_when_suppressed_secret_audit_cannot_be_written() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("rtl.js");
    fs::write(
        &file,
        "const label = \"\u{2067}text\u{2069}\"; // fini:ignore bidi\n",
    )
    .unwrap();

    let output = run_with_unwritable_stderr(&["--check", file.to_str().unwrap()], None);

    assert_eq!(output.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn test_stdin_exits_2_when_suppressed_secret_audit_cannot_be_written() {
    let dir = TempDir::new().unwrap();
    let input = dir.path().join("in.txt");
    fs::write(&input, "x = \"\u{2067}a\u{2069}\"; // fini:ignore\n").unwrap();

    let output = run_with_unwritable_stderr(&["--stdin", "--check"], Some(&input));

    assert_eq!(output.status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn test_check_verbose_exits_2_when_stdout_is_unwritable() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "ok\n").unwrap();

    let output =
        run_with_unwritable_stdout(&["--check", "--verbose", file.to_str().unwrap()], None);

    assert_exit_2_with_error_line(&output, "failed to write to stdout");
}

#[cfg(unix)]
#[test]
fn test_check_report_exits_2_when_stdout_is_unwritable() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "trailing  \n").unwrap();

    let output = run_with_unwritable_stdout(&["--check", file.to_str().unwrap()], None);

    assert_exit_2_with_error_line(&output, "failed to write to stdout");
}

#[cfg(unix)]
#[test]
fn test_fix_diff_exits_2_when_stdout_is_unwritable() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "trailing  \n").unwrap();

    let output = run_with_unwritable_stdout(&["--diff", file.to_str().unwrap()], None);

    assert_exit_2_with_error_line(&output, "failed to write to stdout");
}

#[cfg(unix)]
#[test]
fn test_fix_verbose_exits_2_when_stdout_is_unwritable() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "ok\n").unwrap();

    let output = run_with_unwritable_stdout(&["--verbose", file.to_str().unwrap()], None);

    assert_exit_2_with_error_line(&output, "failed to write to stdout");
}

#[cfg(unix)]
#[test]
fn test_stdin_exits_2_when_stdout_is_unwritable() {
    let dir = TempDir::new().unwrap();
    let input = dir.path().join("in.txt");
    fs::write(&input, "hello\n").unwrap();

    let output = run_with_unwritable_stdout(&["--stdin"], Some(&input));

    assert_exit_2_with_error_line(&output, "Error writing stdout");
}
