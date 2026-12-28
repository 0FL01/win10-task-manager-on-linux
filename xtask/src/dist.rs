/* xtask/src/dist.rs
 *
 * Copyright 2026 Mission Center Developers
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Building the daemon, translations and installing the Cargo application.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const APP_ID: &str = "io.github.taskmanager.TaskManager";
const DOMAIN: &str = "taskmanager";
/// Installed hicolor PNG sizes of the application icon
const ICON_SIZES: [u32; 8] = [16, 22, 24, 32, 48, 64, 128, 256];

fn run(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{cmd:?} failed with {status}"))
    }
}

fn build_magpie(root: &Path) -> Result<PathBuf, String> {
    let target = root.join("target/magpie");
    run(Command::new("cargo")
        .args(["build", "--locked", "--release", "--manifest-path"])
        .arg(root.join("subprojects/magpie/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target))?;
    Ok(target.join("release/magpie"))
}

/// Local development uses the host ABI, with no redistributed libraries or packaging metadata.
pub fn magpie_dev_binary(root: &Path) -> Result<PathBuf, String> {
    let built = build_magpie(root)?;
    let directory = root.join("target/magpie/dev/bin");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let named = directory.join("missioncenter-magpie");
    #[cfg(unix)]
    {
        // The launcher needs the installed name, while current_exe resolves to the original
        // Cargo binary, whose --test intentionally does not require a private GPU bundle.
        match fs::read_link(&named) {
            Ok(target) if target == built => {}
            Ok(_) => return Err(format!("Unexpected daemon link: {}", named.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::os::unix::fs::symlink(&built, &named).map_err(|e| e.to_string())?;
            }
            Err(error) => return Err(format!("{}: {error}", named.display())),
        }
    }
    #[cfg(not(unix))]
    fs::copy(&built, &named).map_err(|e| e.to_string())?;
    run(Command::new(&named).arg("--test"))?;
    Ok(named)
}

/// Builds a completed relocatable daemon tree (bin + private GPU libraries).
pub fn magpie_binary(root: &Path) -> Result<PathBuf, String> {
    let target = root.join("target/magpie");
    stage_magpie(root, &target, &target, false, None)
}

fn release_build(root: &Path, target: &Path, ui: bool, diagnostic: bool) -> Command {
    let mut cmd = Command::new("cargo");
    if diagnostic {
        cmd.arg("+1.96.1")
            .env("CARGO_PROFILE_RELEASE_DEBUG", "2")
            .env("CARGO_PROFILE_RELEASE_STRIP", "none");
    }
    cmd.current_dir(root)
        .args(["build", "--locked", "--release"]);
    if ui {
        cmd.args(["-p", "taskmanager-app"]);
    } else {
        cmd.arg("--manifest-path")
            .arg(root.join("subprojects/magpie/Cargo.toml"));
    }
    if diagnostic {
        cmd.args([
            "--no-default-features",
            "--features",
            if ui {
                "diagnostic-profile,glow,wgpu"
            } else {
                "diagnostic-profile"
            },
        ]);
    }
    cmd.arg("--target-dir").arg(target);
    cmd
}

fn stage_magpie(
    root: &Path,
    target: &Path,
    prefix: &Path,
    diagnostic: bool,
    patchelf: Option<&Path>,
) -> Result<PathBuf, String> {
    run(&mut release_build(root, target, false, diagnostic))?;
    let built = target.join("release/magpie");
    fs::create_dir_all(prefix.join("bin")).map_err(|e| e.to_string())?;
    let named = prefix.join("bin/missioncenter-magpie");
    fs::copy(&built, &named).map_err(|e| e.to_string())?;
    let mut bundle = Command::new("python3");
    bundle
        .arg(root.join("support/bundle-gpu-libs.py"))
        .arg("--binary")
        .arg(&named)
        .arg("--dest")
        .arg(prefix.join("lib/taskmanager/gpu"));
    if let Some(path) = patchelf {
        bundle.env("PATCHELF", path);
    }
    run(&mut bundle)?;
    run(Command::new(&named).arg("--test"))?;
    Ok(named)
}

fn diagnostic_patchelf(root: &Path) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("PATCHELF") {
        return Ok(path.into());
    }
    let executable = |path: &Path| {
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let candidates = std::env::split_paths(&path)
        .map(|dir| dir.join("patchelf"))
        .chain([
            root.join("target/gpu-bundle-tools/bin/patchelf"),
            root.join("target/gpu-bundle-tools/gpu-patchelf"),
        ]);
    candidates.into_iter().find(|p| executable(p)).ok_or_else(|| {
        "patchelf >= 0.18 is required; set PATCHELF or provide target/gpu-bundle-tools/bin/patchelf"
            .into()
    })
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

/// A local, symbol-bearing release bundle; normal build/install targets are untouched.
pub fn diagnostic(args: &[String]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("diagnostic takes no arguments".into());
    }
    let root = crate::root();
    let diagnostic = root.join("target/diagnostic");
    let bundle = diagnostic.join("bundle");
    let stage = diagnostic.join("bundle-stage");
    let patchelf = diagnostic_patchelf(&root)?;
    run(Command::new(&patchelf).arg("--version"))?;
    run(&mut release_build(
        &root,
        &diagnostic.join("ui"),
        true,
        true,
    ))?;
    if stage.exists() {
        fs::remove_dir_all(&stage).map_err(|e| e.to_string())?;
    }
    stage_magpie(
        &root,
        &diagnostic.join("magpie"),
        &stage,
        true,
        Some(&patchelf),
    )?;
    fs::copy(
        diagnostic.join("ui/release/taskmanager"),
        stage.join("bin/taskmanager"),
    )
    .map_err(|e| e.to_string())?;
    hwdb(&root, &stage.join("share/missioncenter"))?;
    compile_mo(&root, &stage.join("share/locale"))?;
    // Publish only after the helper has verified libraries, notices and relative RUNPATH.
    if bundle.exists() {
        fs::remove_dir_all(&bundle).map_err(|e| e.to_string())?;
    }
    fs::rename(&stage, &bundle).map_err(|e| e.to_string())?;
    let binary = bundle.join("bin/taskmanager");
    println!("diagnostic binary: {}", binary.display());
    println!(
        "run locally:\nenv MC_MAGPIE_HW_DB={} MC_LOCALEDIR={} {}",
        shell_quote(&bundle.join("share/missioncenter/hw.db")),
        shell_quote(&bundle.join("share/locale")),
        shell_quote(&binary),
    );
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let destination = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn hwdb(root: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let dir = root.join("subprojects/magpie/platform-linux/hwdb");
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    run(Command::new("python3")
        .arg(dir.join("generate_hwdb.py"))
        .arg("--output")
        .arg(out_dir)
        .arg(dir.join("20-pci-vendor-model.hwdb"))
        .arg(dir.join("20-usb-vendor-model.hwdb")))?;
    Ok(out_dir.join("hw.db"))
}

fn languages(root: &Path) -> Result<Vec<String>, String> {
    let path = root.join("po/LINGUAS");
    let source = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_languages(&source)
}

fn parse_languages(source: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for line in source.lines() {
        for lang in line
            .split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace()
        {
            let (base, region) = match lang.split_once('_') {
                Some((base, region)) => (base, Some(region)),
                None => (lang, None),
            };
            let valid = matches!(base.len(), 2 | 3)
                && base.bytes().all(|b| b.is_ascii_lowercase())
                && region.is_none_or(|r| r.len() == 2 && r.bytes().all(|b| b.is_ascii_uppercase()));
            if !valid || lang == "en" {
                return Err(format!("invalid locale identifier in LINGUAS: {lang}"));
            }
            if result.iter().any(|value| value == lang) {
                return Err(format!("duplicate locale identifier in LINGUAS: {lang}"));
            }
            result.push(lang.to_owned());
        }
    }
    if result.is_empty() {
        return Err("LINGUAS is empty".into());
    }
    Ok(result)
}

pub fn compile_mo(root: &Path, out: &Path) -> Result<(), String> {
    for lang in languages(root)? {
        let dir = out.join(&lang).join("LC_MESSAGES");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        run(Command::new("msgfmt")
            .arg("-o")
            .arg(dir.join(format!("{DOMAIN}.mo")))
            .arg(root.join(format!("po/{lang}.po"))))?;
    }
    Ok(())
}

/// Keep the existing cargo xtask pot entry point, but share the extractor
/// and its pinned gettext contract with contributors and the CI check.
pub fn update_pot(root: &Path) -> Result<(), String> {
    run(Command::new("python3")
        .current_dir(root)
        .arg(root.join("support/i18n.py"))
        .arg("pot"))
}

pub fn install(args: &[String]) -> Result<(), String> {
    let root = crate::root();
    let mut prefix = PathBuf::from("/usr/local");
    let mut destdir: Option<PathBuf> = None;
    let mut data_only = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--prefix" => prefix = it.next().map(PathBuf::from).unwrap_or(prefix),
            "--destdir" => destdir = it.next().map(PathBuf::from),
            "--data-only" => data_only = true,
            _ => {}
        }
    }
    let base = match &destdir {
        Some(d) => d.join(prefix.strip_prefix("/").unwrap_or(&prefix)),
        None => prefix.clone(),
    };
    let share = base.join("share");
    let mkdir = |p: &Path| fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()));
    let copy = |from: &Path, to: &Path| {
        fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
    };

    // Third-party source modifications and license notices must ship even for
    // packagers that build the binaries themselves. Keep the upstream W3C
    // keyboard notice intact as well as the crate's Apache license.
    let licenses = share.join("licenses/taskmanager");
    mkdir(&licenses)?;
    for (from, to) in [
        ("third_party/winit-0.30.13/LICENSE", "Winit-Apache-2.0.txt"),
        ("third_party/winit-0.30.13/BACKPORT.md", "Winit-BACKPORT.md"),
        (
            "packaging/licenses/Winit-W3C-NOTICE.txt",
            "Winit-W3C-NOTICE.txt",
        ),
    ] {
        let installed = licenses.join(to);
        copy(&root.join(from), &installed)?;
        fs::set_permissions(installed, fs::Permissions::from_mode(0o644))
            .map_err(|e| e.to_string())?;
    }

    // `--data-only`: translations, desktop entry, metainfo and icons (packagers that build
    // the binaries themselves, e.g. Flatpak)
    if !data_only {
        let locale_dir = prefix.join("share/locale");
        run(release_build(&root, &root.join("target"), true, false)
            .env("MC_LOCALEDIR", &locale_dir))?;

        mkdir(&base.join("bin"))?;
        copy(
            &root.join("target/release/taskmanager"),
            &base.join("bin/taskmanager"),
        )?;
        install_optional_hardware_files(&root, &prefix, destdir.as_deref())?;
        // The Mission Center statistics backend keeps its own names
        copy(
            &magpie_binary(&root)?,
            &base.join("bin/missioncenter-magpie"),
        )?;
        let gpu_dir = base.join("lib/taskmanager/gpu");
        if gpu_dir.exists() {
            fs::remove_dir_all(&gpu_dir).map_err(|e| e.to_string())?;
        }
        copy_tree(&root.join("target/magpie/lib/taskmanager/gpu"), &gpu_dir)?;
        // Only the daemon uses monitoring libraries; do not alter the UI's driver lookup.
        // Verify the staged tree too, so an incomplete install cannot be packaged.
        run(Command::new("python3")
            .arg(root.join("support/bundle-gpu-libs.py"))
            .arg("--verify")
            .arg("--dest")
            .arg(&gpu_dir)
            .arg("--binary")
            .arg(base.join("bin/missioncenter-magpie")))?;
        run(Command::new(base.join("bin/missioncenter-magpie")).arg("--test"))?;

        mkdir(&share.join("missioncenter"))?;
        copy(
            &hwdb(&root, &root.join("target/hwdb"))?,
            &share.join("missioncenter/hw.db"),
        )?;
    }

    compile_mo(&root, &share.join("locale"))?;

    mkdir(&share.join("applications"))?;
    run(Command::new("msgfmt")
        .args(["--desktop", "-d"])
        .arg(root.join("po"))
        .arg("--template")
        .arg(root.join(format!("data/{APP_ID}.desktop.in")))
        .arg("-o")
        .arg(share.join(format!("applications/{APP_ID}.desktop"))))?;
    mkdir(&share.join("metainfo"))?;
    run(Command::new("msgfmt")
        .args(["--xml", "-d"])
        .arg(root.join("po"))
        .arg("--template")
        .arg(root.join(format!("data/{APP_ID}.metainfo.xml.in")))
        .arg("-o")
        .arg(share.join(format!("metainfo/{APP_ID}.metainfo.xml"))))?;

    for size in ICON_SIZES {
        let sub = format!("{size}x{size}/apps");
        let name = format!("{APP_ID}.png");
        let dir = share.join("icons/hicolor").join(&sub);
        mkdir(&dir)?;
        copy(
            &root.join("data/icons/hicolor").join(&sub).join(&name),
            &dir.join(&name),
        )?;
    }

    println!("installed into {}", base.display());
    Ok(())
}

/// Install just the optional host component, without rebuilding/bundling the application.
pub fn install_hardware(args: &[String]) -> Result<(), String> {
    let mut prefix = PathBuf::from("/usr");
    let mut destdir = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--prefix" => prefix = PathBuf::from(it.next().ok_or("Missing --prefix value")?),
            "--destdir" => {
                destdir = Some(PathBuf::from(it.next().ok_or("Missing --destdir value")?))
            }
            _ => return Err(format!("Unknown install-hardware argument: {arg}")),
        }
    }
    install_hardware_files(&crate::root(), &prefix, destdir.as_deref())
}

fn hardware_prefix_supported(prefix: &Path) -> bool {
    // Exact spellings: no relative prefixes or paths containing `..` in a staging root.
    matches!(prefix.as_os_str().to_str(), Some("/usr" | "/usr/local"))
}

fn install_optional_hardware_files(
    root: &Path,
    prefix: &Path,
    destdir: Option<&Path>,
) -> Result<(), String> {
    if !hardware_prefix_supported(prefix) {
        println!(
            "Skipping optional hardware helper: prefix {} is unsupported (use /usr or /usr/local).",
            prefix.display()
        );
        return Ok(());
    }
    install_hardware_files(root, prefix, destdir)
}

fn install_hardware_files(
    root: &Path,
    prefix: &Path,
    destdir: Option<&Path>,
) -> Result<(), String> {
    if !hardware_prefix_supported(prefix) {
        return Err("Hardware helper prefix must be /usr or /usr/local.".into());
    }
    let staged = |path: &Path| match destdir {
        Some(directory) => directory.join(path.strip_prefix("/").unwrap()),
        None => path.to_path_buf(),
    };
    let base = staged(prefix);
    let helper = base.join("libexec/taskmanager-hardware");
    fs::create_dir_all(helper.parent().unwrap()).map_err(|e| e.to_string())?;
    fs::copy(root.join("support/taskmanager-hardware"), &helper).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    for (source, destination) in [
        (
            "taskmanager-hardware.service",
            prefix.join("lib/systemd/system/taskmanager-hardware.service"),
        ),
        (
            "taskmanager-hardware.socket",
            prefix.join("lib/systemd/system/taskmanager-hardware.socket"),
        ),
        (
            "io.github.taskmanager.hardware.policy",
            PathBuf::from("/usr/share/polkit-1/actions/io.github.taskmanager.hardware.policy"),
        ),
    ] {
        // Polkit actions are discovered under /usr/share even for a /usr/local helper.
        let target = staged(&destination);
        fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
        let content =
            fs::read_to_string(root.join("data").join(source)).map_err(|e| e.to_string())?;
        fs::write(
            target,
            content.replace(
                "/usr/libexec/taskmanager-hardware",
                &prefix
                    .join("libexec/taskmanager-hardware")
                    .to_string_lossy(),
            ),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Builds a Fedora RPM from a fresh staged install (`packaging/rpm/taskmanager.spec`).
pub fn rpm(_args: &[String]) -> Result<(), String> {
    let root = crate::root();
    let stage = root.join("target/rpm-stage");
    let topdir = root.join("target/rpmbuild");
    let _ = fs::remove_dir_all(&stage);
    install(&[
        "--prefix".into(),
        "/usr".into(),
        "--destdir".into(),
        stage.display().to_string(),
    ])?;
    for d in ["BUILD", "RPMS", "SOURCES", "SPECS", "SRPMS", "BUILDROOT"] {
        fs::create_dir_all(topdir.join(d)).map_err(|e| e.to_string())?;
    }
    let version = env!("CARGO_PKG_VERSION");
    // Release number of the package (`MC_RPM_RELEASE`, default 9 in the spec)
    let release = std::env::var("MC_RPM_RELEASE").unwrap_or_else(|_| "14".into());
    run(Command::new("rpmbuild")
        .arg("-bb")
        .arg(root.join("packaging/rpm/taskmanager.spec"))
        .arg("--define")
        .arg(format!("_topdir {}", topdir.display()))
        .arg("--define")
        .arg(format!("stagedir {}", stage.display()))
        .arg("--define")
        .arg(format!("srcroot {}", root.display()))
        .arg("--define")
        .arg(format!("mc_version {version}"))
        .arg("--define")
        .arg(format!("mc_release {release}")))?;
    println!("RPMs in {}", topdir.join("RPMS").display());
    Ok(())
}

#[cfg(test)]
mod hardware_tests {
    use super::*;

    #[test]
    fn staged_helper_install_has_matching_exec_policy_and_units() {
        let directory = std::env::temp_dir().join(format!(
            "taskmanager-helper-install-test-{}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        for (index, prefix) in ["/usr", "/usr/local"].into_iter().enumerate() {
            let stage = directory.join(index.to_string());
            let base = stage.join(prefix.strip_prefix('/').unwrap());
            install_hardware(&[
                "--prefix".into(),
                prefix.into(),
                "--destdir".into(),
                stage.display().to_string(),
            ])
            .unwrap();
            let helper = base.join("libexec/taskmanager-hardware");
            assert!(helper.is_file());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(&helper).unwrap().permissions().mode() & 0o777,
                    0o755
                );
            }
            let service =
                fs::read_to_string(base.join("lib/systemd/system/taskmanager-hardware.service"))
                    .unwrap();
            let policy = fs::read_to_string(
                stage.join("usr/share/polkit-1/actions/io.github.taskmanager.hardware.policy"),
            )
            .unwrap();
            assert!(service.contains(&format!(
                "ExecStart={prefix}/libexec/taskmanager-hardware serve"
            )));
            assert!(policy.contains(&format!(
                ">{prefix}/libexec/taskmanager-hardware</annotate>"
            )));
            assert!(policy.contains(">enable</annotate>"));
            let socket =
                fs::read_to_string(base.join("lib/systemd/system/taskmanager-hardware.socket"))
                    .unwrap();
            assert!(socket.contains("ListenStream=/run/taskmanager-hardware.sock"));
            assert!(!stage.join("var/lib/taskmanager-hardware").exists());
            if prefix == "/usr/local" {
                assert!(!base.join("share/polkit-1/actions").exists());
            }
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn arbitrary_app_prefix_skips_optional_helper_but_explicit_install_rejects_it() {
        // Invalid roots prove skipping happens before any helper I/O.
        let root = Path::new("/missing-taskmanager-source");
        for prefix in ["/opt/taskmanager", "relative", "/usr/../usr", "/usr/local/"] {
            assert!(install_optional_hardware_files(root, Path::new(prefix), None).is_ok());
            assert!(
                install_hardware_files(root, Path::new(prefix), None)
                    .unwrap_err()
                    .contains("/usr or /usr/local")
            );
        }
        assert!(hardware_prefix_supported(Path::new("/usr")));
        assert!(hardware_prefix_supported(Path::new("/usr/local")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_builds_are_locked_symbol_bearing_and_isolated() {
        let root = crate::root();
        for (ui, directory) in [(true, "ui"), (false, "magpie")] {
            let target = root.join("target/diagnostic").join(directory);
            let cmd = release_build(&root, &target, ui, true);
            let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
            assert_eq!(&args[..4], &["+1.96.1", "build", "--locked", "--release"]);
            assert_eq!(args[4], if ui { "-p" } else { "--manifest-path" });
            assert_eq!(args[6], "--no-default-features");
            assert_eq!(args[7], "--features");
            assert_eq!(
                args[8],
                if ui {
                    "diagnostic-profile,glow,wgpu"
                } else {
                    "diagnostic-profile"
                }
            );
            assert_eq!(args[9], "--target-dir");
            assert_eq!(args[10], target.to_string_lossy());
            let env: Vec<_> = cmd.get_envs().collect();
            assert_eq!(
                env,
                vec![
                    (
                        std::ffi::OsStr::new("CARGO_PROFILE_RELEASE_DEBUG"),
                        Some(std::ffi::OsStr::new("2")),
                    ),
                    (
                        std::ffi::OsStr::new("CARGO_PROFILE_RELEASE_STRIP"),
                        Some(std::ffi::OsStr::new("none")),
                    ),
                ]
            );
        }
        for ui in [false, true] {
            let normal = release_build(&root, &root.join("target/production"), ui, false);
            let args: Vec<_> = normal.get_args().map(|arg| arg.to_string_lossy()).collect();
            assert_eq!(args[0], "build");
            assert!(
                !args
                    .iter()
                    .any(|arg| arg.contains("diagnostic") || arg == "--no-default-features")
            );
            assert_eq!(normal.get_envs().count(), 0);
        }
    }

    #[test]
    fn diagnostic_rejects_arguments_before_building() {
        assert!(
            diagnostic(&["--rpm".into()])
                .unwrap_err()
                .contains("no arguments")
        );
    }

    #[test]
    fn printed_command_quotes_spaces_and_apostrophes() {
        assert_eq!(shell_quote(Path::new("/a b/c'd")), "'/a b/c'\\''d'");
    }
}

#[cfg(test)]
mod linguas_tests {
    use super::parse_languages;

    #[test]
    fn comments_and_canonical_locale_tokens() {
        assert_eq!(
            parse_languages("# languages\ncs ru # comments\npt_BR\nzh_TW\n").unwrap(),
            ["cs", "ru", "pt_BR", "zh_TW"]
        );
    }

    #[test]
    fn invalid_or_duplicate_locales_are_rejected() {
        for invalid in [
            "",
            "# only comment",
            "ru ru",
            "../ru",
            "ru.UTF-8",
            "pt_br",
            "en",
            "/tmp",
        ] {
            assert!(parse_languages(invalid).is_err(), "{invalid}");
        }
    }
}
