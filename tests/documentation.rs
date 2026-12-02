use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn markdown_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            markdown_files(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            files.push(path);
        }
    }
}

fn heading_slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

#[test]
fn documentation_links_resolve() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("Readme.md"), root.join("CLAUDE.md")];
    markdown_files(&root.join("docs"), &mut files);

    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for part in text.split("](").skip(1) {
            let link = part.split(')').next().unwrap();
            if link.contains("://") || link.starts_with("mailto:") {
                continue;
            }
            let (target, anchor) = link.split_once('#').unwrap_or((link, ""));
            let destination = if target.is_empty() {
                file.clone()
            } else {
                file.parent().unwrap().join(target)
            };
            assert!(
                destination.is_file(),
                "{}: broken link {link}",
                file.display()
            );
            if !anchor.is_empty() {
                let target_text = fs::read_to_string(&destination).unwrap();
                let found = target_text.lines().any(|line| {
                    let heading = line.trim_start_matches('#');
                    heading.len() < line.len() && heading_slug(heading) == anchor
                });
                assert!(found, "{}: broken anchor {link}", file.display());
            }
        }
    }
}

#[test]
fn readme_indexes_each_documentation_type() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = fs::read_to_string(root.join("Readme.md")).unwrap();
    for category in ["tutorials", "how-to", "reference", "explanation"] {
        assert!(readme.contains(&format!("docs/{category}/")));
    }
}

#[test]
fn cli_reference_covers_help_options() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let reference = fs::read_to_string(root.join("docs/reference/cli.md")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sav1n"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for line in help
        .lines()
        .filter(|line| line.trim_start().starts_with('-'))
    {
        for word in line.split_whitespace() {
            let option = word.trim_end_matches(',');
            if option.starts_with("--") {
                assert!(reference.contains(option), "CLI reference missing {option}");
            }
        }
    }
}
