// luxpkg - Package manager for Ariax
// Copyright (c) 2026 Ariax Contributors
// SPDX-License-Identifier: MIT

use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::process;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_usage() {
    println!("luxpkg {}", VERSION);
    println!("Usage: luxpkg <command> [arguments]");
    println!();
    println!("Commands:");
    println!("  checksum <Luxfile>   Download source and write SHA256 to the recipe");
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
    // Note: This is a naive string replacement. It works for now, but eventually
    // we should either use a proper shell parser or strictly evaluate the Luxfile.
    let pkgname = extract_var(&content, "pkgname").unwrap_or_default();
    let pkgver = extract_var(&content, "pkgver").unwrap_or_default();
    
    let expanded_url = source_url
        .replace("$pkgname", &pkgname)
        .replace("$pkgver", &pkgver);

    println!("Fetching: {}", expanded_url);

    // 4. Download the file (ureq is synchronous, so it blocks until done)
    let response = match ureq::get(&expanded_url).call() {
        Ok(resp) => resp,
        Err(e) => {
            eprintln!("error: failed to download: {}", e);
            process::exit(1);
        }
    };

    // 5. Read the body and hash it
    // For large files we'd stream this to disk, but hashing in memory is fine for now.
    let mut reader = response.into_reader();
    let mut hasher = Sha256::new();
    
    // std::io::copy is a very efficient way to stream data through a hasher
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
        "help" | "--help" | "-h" => print_usage(),
        other => {
            eprintln!("error: unknown command '{}'", other);
            eprintln!("Run 'luxpkg help' for usage.");
            process::exit(1);
        }
    }
}
