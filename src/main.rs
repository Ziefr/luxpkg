// luxpkg - Package manager for Ariax
// Copyright (c) 2026 Ariax Contributors
// SPDX-License-Identifier: MIT

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::process;
use tar::Archive;
use tempfile::tempdir;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_usage() {
    println!("luxpkg {}", VERSION);
    println!("Usage: luxpkg <command> [arguments]");
    println!();
    println!("Commands:");
    println!("  checksum <Luxfile>   Download source and write SHA256 to the recipe");
    println!("  build <Luxfile>      Download, extract, and compile source");
    println!("  version              Print version information");
    println!("  help                 Show this message");
}

fn cmd_version() {
    println!("luxpkg {}", VERSION);
    println!("Part of the Ariax project.");
}

/// Extracts the value of a variable from a shell-like Luxfile.
/// E.g., `source="http://..."` returns "http://...".
fn extract_var(content: &str, var_name: &str) -> Option<String> {
    let prefix = format!("{}=", var_name);
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(&prefix) {
            // Remove the prefix and strip any surrounding quotes
            let val = trimmed[prefix.len()..].trim_matches(|c| c == '"' || c == '\'');
            return Some(val.to_string());
        }
    }
    None
}

fn cmd_checksum(luxfile_path: &str) {
    // 1. Read the Luxfile
    let content = match fs::read_to_string(luxfile_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: could not read '{}': {}", luxfile_path, e);
            process::exit(1);
        }
    };

    // 2. Extract the source URL
    let source_url = match extract_var(&content, "source") {
        Some(url) => url,
        None => {
            eprintln!("error: no 'source' variable found in {}", luxfile_path);
            process::exit(1);
        }
    };

    // 3. Expand basic variables ($pkgname, $pkgver)
    let pkgname = extract_var(&content, "pkgname").unwrap_or_default();
    let pkgver = extract_var(&content, "pkgver").unwrap_or_default();
    
    let expanded_url = source_url
        .replace("$pkgname", &pkgname)
        .replace("$pkgver", &pkgver);

    println!("Fetching: {}", expanded_url);

    // 4. Download the file
    let response = match ureq::get(&expanded_url).call() {
        Ok(resp) => resp,
        Err(e) => {
            eprintln!("error: failed to download: {}", e);
            process::exit(1);
        }
    };

    // 5. Read the body and hash it
    let mut reader = response.into_reader();
    let mut hasher = Sha256::new();
    
    if let Err(e) = std::io::copy(&mut reader, &mut hasher) {
        eprintln!("error: failed to read response body: {}", e);
        process::exit(1);
    }

    let hash_bytes = hasher.finalize();
    let hash_hex = hex::encode(hash_bytes);
    println!("SHA256:  {}", hash_hex);

    // 6. Write the hash back into the Luxfile
    let updated_content = content.replace("sha256=\"\"", &format!("sha256=\"{}\"", hash_hex));
    
    if let Err(e) = fs::write(luxfile_path, updated_content) {
        eprintln!("error: failed to update '{}': {}", luxfile_path, e);
        process::exit(1);
    }
    
    println!("Successfully updated {}", luxfile_path);
}

fn cmd_build(luxfile_path: &str) {
    // 1. Read and parse the Luxfile
    let content = match fs::read_to_string(luxfile_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: could not read '{}': {}", luxfile_path, e);
            process::exit(1);
        }
    };

    let pkgname = extract_var(&content, "pkgname").unwrap_or_else(|| {
        eprintln!("error: missing 'pkgname' in Luxfile");
        process::exit(1);
    });
    
    let pkgver = extract_var(&content, "pkgver").unwrap_or_else(|| {
        eprintln!("error: missing 'pkgver' in Luxfile");
        process::exit(1);
    });

    let source_url = extract_var(&content, "source").unwrap_or_else(|| {
        eprintln!("error: missing 'source' in Luxfile");
        process::exit(1);
    }).replace("$pkgname", &pkgname).replace("$pkgver", &pkgver);

    // 2. Create a temporary workspace
    let workspace = match tempdir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("error: could not create temporary workspace: {}", e);
            process::exit(1);
        }
    };
    
    println!("Workspace created at: {:?}", workspace.path());
    println!("Downloading: {}", source_url);

    // 3. Download the source
    let response = match ureq::get(&source_url).call() {
        Ok(resp) => resp,
        Err(e) => {
            eprintln!("error: failed to download: {}", e);
            process::exit(1);
        }
    };

    // 4. Extract the .tar.gz into the workspace
    let mut reader = response.into_reader();
    let tar_gz = GzDecoder::new(&mut reader);
    let mut archive = Archive::new(tar_gz);
    
    println!("Extracting source...");
    if let Err(e) = archive.unpack(workspace.path()) {
        eprintln!("error: failed to extract archive: {}", e);
        process::exit(1);
    }

    // 5. Prepare directories for the recipe
    let src_dir = workspace.path().join(format!("{}-{}", pkgname, pkgver));
    let pkg_dir = workspace.path().join("pkgdir");
    
    if let Err(e) = fs::create_dir_all(&pkg_dir) {
        eprintln!("error: failed to create pkgdir: {}", e);
        process::exit(1);
    }

    println!("Source extracted to: {:?}", src_dir);
    println!("Executing build recipe for {}...", pkgname);

    // 6. Execute the recipe using Bash
    // We pass the environment variables and source the Luxfile.
    let bash_script = format!(
        r#"
        set -e
        export srcdir="{}"
        export pkgdir="{}"
        export pkgname="{}"
        export pkgver="{}"
        
        source "{}"
        
        if declare -f prepare > /dev/null; then prepare; fi
        if declare -f build > /dev/null; then build; fi
        if declare -f check > /dev/null; then check; fi
        if declare -f install > /dev/null; then install; fi
        "#,
        workspace.path().display(),
        pkg_dir.display(),
        pkgname,
        pkgver,
        luxfile_path
    );

    let status = std::process::Command::new("bash")
        .arg("-c")
        .arg(&bash_script)
        .status()
        .expect("Failed to execute bash");

    if !status.success() {
        eprintln!("error: build recipe failed");
        process::exit(1);
    }

    println!("Build completed successfully!");
    println!("Files would be installed from: {:?}", pkg_dir);
    println!("(Note: Actual system installation is the next milestone.)");
}

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        print_usage();
        process::exit(1);
    }

    match args[1].as_str() {
        "version" => cmd_version(),
        "checksum" => {
            if args.len() < 3 {
                eprintln!("error: 'checksum' requires a Luxfile path");
                process::exit(1);
            }
            cmd_checksum(&args[2]);
        }
        "build" => {
            if args.len() < 3 {
                eprintln!("error: 'build' requires a Luxfile path");
                process::exit(1);
            }
            cmd_build(&args[2]);
        }
        "help" | "--help" | "-h" => print_usage(),
        other => {
            eprintln!("error: unknown command '{}'", other);
            eprintln!("Run 'luxpkg help' for usage.");
            process::exit(1);
        }
    }
}
