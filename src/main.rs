// luxpkg - Package manager for Ariax
// Copyright (c) 2026 Ariax Contributors
// SPDX-License-Identifier: MIT

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::process;
use tar::{Archive, Builder};
use tempfile::tempdir;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_usage() {
    println!("luxpkg {}", VERSION);
    println!("Usage: luxpkg <command> [arguments]");
    println!();
    println!("Commands:");
    println!("  checksum <Luxfile>   Download source and write SHA256 to the recipe");
    println!("  build <Luxfile>      Download, extract, and compile source (verifies hash)");
    println!("  package <Luxfile>    Build and create a .lux binary package");
    println!("  install <file.lux>   Install a .lux package to the system (requires root)");
    println!("  version              Print version information");
    println!("  help                 Show this message");
}

fn cmd_version() {
    println!("luxpkg {}", VERSION);
    println!("Part of the Ariax project.");
}

/// Extracts the value of a variable from a shell-like Luxfile.
fn extract_var(content: &str, var_name: &str) -> Option<String> {
    let prefix = format!("{}=", var_name);
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with(&prefix) {
            let val = trimmed[prefix.len()..].trim_matches(|c| c == '"' || c == '\'');
            return Some(val.to_string());
        }
    }
    None
}

fn cmd_checksum(luxfile_path: &str) {
    let content = fs::read_to_string(luxfile_path).expect("Failed to read Luxfile");
    let source_url = extract_var(&content, "source").expect("No 'source' variable found");
    let pkgname = extract_var(&content, "pkgname").unwrap_or_default();
    let pkgver = extract_var(&content, "pkgver").unwrap_or_default();
    
    let expanded_url = source_url
        .replace("$pkgname", &pkgname)
        .replace("$pkgver", &pkgver);

    println!("Fetching: {}", expanded_url);
    let response = ureq::get(&expanded_url).call().expect("Download failed");
    let mut reader = response.into_reader();
    let mut hasher = Sha256::new();
    
    std::io::copy(&mut reader, &mut hasher).expect("Failed to hash file");
    let hash_hex = hex::encode(hasher.finalize());
    println!("SHA256:  {}", hash_hex);

    let updated_content = content.replace("sha256=\"\"", &format!("sha256=\"{}\"", hash_hex));
    fs::write(luxfile_path, updated_content).expect("Failed to write Luxfile");
    println!("Successfully updated {}", luxfile_path);
}

// Core function to handle the build process securely
fn compile_recipe(luxfile_path: &str) -> std::path::PathBuf {
    let content = fs::read_to_string(luxfile_path).expect("Failed to read Luxfile");
    let pkgname = extract_var(&content, "pkgname").expect("Missing pkgname");
    let pkgver = extract_var(&content, "pkgver").expect("Missing pkgver");
    
    let source_url = extract_var(&content, "source")
        .expect("Missing source")
        .replace("$pkgname", &pkgname)
        .replace("$pkgver", &pkgver);
        
    let expected_hash = extract_var(&content, "sha256").unwrap_or_default();

    // 1. Security Check: Ensure a hash is provided
    if expected_hash.is_empty() {
        eprintln!("error: Luxfile does not specify a sha256 hash. Run 'luxpkg checksum' first.");
        process::exit(1);
    }

    let workspace = tempdir().expect("Failed to create temp dir");
    println!("Workspace created at: {:?}", workspace.path());
    println!("Downloading: {}", source_url);

    let response = ureq::get(&source_url).call().expect("Download failed");
    let mut reader = response.into_reader();
    
    // Read the entire response into memory to hash it before extracting.
    let mut buffer = Vec::new();
    if let Err(e) = std::io::copy(&mut reader, &mut buffer) {
        eprintln!("error: failed to download source: {}", e);
        process::exit(1);
    }

    // 2. Verify the hash
    println!("Verifying SHA256 checksum...");
    let mut hasher = Sha256::new();
    hasher.update(&buffer);
    let actual_hash = hex::encode(hasher.finalize());

    if actual_hash != expected_hash {
        eprintln!("error: SECURITY ALERT! Checksum mismatch.");
        eprintln!("Expected: {}", expected_hash);
        eprintln!("Actual:   {}", actual_hash);
        eprintln!("The source file may have been tampered with. Aborting.");
        process::exit(1);
    }
    println!("Checksum verified successfully.");

    // 3. Extract the source from the memory buffer
    println!("Extracting source...");
    let mut cursor = std::io::Cursor::new(buffer);
    let tar_gz = GzDecoder::new(&mut cursor);
    let mut archive = Archive::new(tar_gz);
    archive.unpack(workspace.path()).expect("Extraction failed");

    let pkg_dir = workspace.path().join("pkgdir");
    fs::create_dir_all(&pkg_dir).expect("Failed to create pkgdir");

    // 4. Execute the recipe
    println!("Executing build recipe for {}...", pkgname);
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
        workspace.path().display(), pkg_dir.display(), pkgname, pkgver, luxfile_path
    );

    let status = std::process::Command::new("bash")
        .arg("-c").arg(&bash_script).status().expect("Bash failed");

    if !status.success() {
        eprintln!("error: build recipe failed");
        process::exit(1);
    }
    println!("Build completed successfully!");
    
    // 5. Move to a persistent directory so 'package' can use it
    let persistent_pkg_dir = std::env::temp_dir().join(format!("luxpkg-pkg-{}", pkgname));
    if persistent_pkg_dir.exists() {
        fs::remove_dir_all(&persistent_pkg_dir).unwrap();
    }
    fs::create_dir_all(&persistent_pkg_dir).unwrap();
    
    let cp_status = std::process::Command::new("cp")
        .arg("-a")
        .arg(format!("{}/.", pkg_dir.display()))
        .arg(&persistent_pkg_dir)
        .status().expect("cp failed");
        
    if !cp_status.success() {
        eprintln!("error: failed to copy pkgdir");
        process::exit(1);
    }

    persistent_pkg_dir
}

fn cmd_build(luxfile_path: &str) {
    let pkg_dir = compile_recipe(luxfile_path);
    println!("Files would be installed from: {:?}", pkg_dir);
    println!("(Note: Use 'luxpkg package' to create a distributable binary package.)");
}

fn cmd_package(luxfile_path: &str) {
    let content = fs::read_to_string(luxfile_path).expect("Failed to read Luxfile");
    let pkgname = extract_var(&content, "pkgname").expect("Missing pkgname");
    let pkgver = extract_var(&content, "pkgver").expect("Missing pkgver");
    
    println!("--- Starting package process for {} ---", pkgname);
    let pkg_dir = compile_recipe(luxfile_path);

    let package_filename = format!("{}-{}.lux", pkgname, pkgver);
    let package_path = env::current_dir().unwrap().join(&package_filename);
    
    println!("Creating package: {:?}", package_path);
    let tar_file = File::create(&package_path).expect("Failed to create package file");
    let zstd_encoder = zstd::Encoder::new(tar_file, 3).expect("Failed to create zstd encoder");
    let mut tar_builder = Builder::new(zstd_encoder);

    let luxinfo_content = format!("pkgname={}\npkgver={}\n", pkgname, pkgver);
    let mut header = tar::Header::new_gnu();
    header.set_size(luxinfo_content.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar_builder.append_data(&mut header, ".LUXINFO", luxinfo_content.as_bytes())
        .expect("Failed to add .LUXINFO to package");

    println!("Packing files from: {:?}", pkg_dir);
    tar_builder.append_dir_all(".", &pkg_dir).expect("Failed to pack pkgdir");

    let zstd_encoder = tar_builder.into_inner().expect("Failed to finish tar");
    zstd_encoder.finish().expect("Failed to finish zstd");

    println!("Successfully created package: {}", package_filename);
}

fn cmd_install(package_path: &str) {
    println!("Installing package: {}", package_path);
    
    let file = match File::open(package_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: could not open package '{}': {}", package_path, e);
            process::exit(1);
        }
    };

    let zstd_decoder = zstd::Decoder::new(file).expect("Failed to create zstd decoder");
    let mut archive = Archive::new(zstd_decoder);
    
    println!("Extracting files to / ...");
    if let Err(e) = archive.unpack("/") {
        eprintln!("error: failed to extract package: {}", e);
        process::exit(1);
    }

    let db_dir = "/var/lib/luxpkg";
    if let Err(e) = fs::create_dir_all(db_dir) {
        eprintln!("error: failed to create database directory: {}", e);
        process::exit(1);
    }
    
    let db_file = format!("{}/installed.txt", db_dir);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(db_file)
        .expect("Failed to open database file");
        
    if let Err(e) = writeln!(file, "{}", package_path) {
        eprintln!("error: failed to update database: {}", e);
        process::exit(1);
    }

    println!("Successfully installed {}!", package_path);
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
            if args.len() < 3 { eprintln!("error: missing Luxfile"); process::exit(1); }
            cmd_checksum(&args[2]);
        }
        "build" => {
            if args.len() < 3 { eprintln!("error: missing Luxfile"); process::exit(1); }
            cmd_build(&args[2]);
        }
        "package" => {
            if args.len() < 3 { eprintln!("error: missing Luxfile"); process::exit(1); }
            cmd_package(&args[2]);
        }
        "install" => {
            if args.len() < 3 { eprintln!("error: missing .lux package"); process::exit(1); }
            cmd_install(&args[2]);
        }
        "help" | "--help" | "-h" => print_usage(),
        other => {
            eprintln!("error: unknown command '{}'", other);
            eprintln!("Run 'luxpkg help' for usage.");
            process::exit(1);
        }
    }
}
