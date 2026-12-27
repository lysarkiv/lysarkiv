//! `cargo xtask bundle-mac`: an unsigned, local-only macOS app bundle.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{help, icon};

const APP_NAME: &str = "Lysarkiv";
const BUNDLE_ID: &str = "io.github.lysarkiv.lysarkiv";
const PACKAGE: &str = "lysarkiv";
const EXECUTABLE: &str = "lysarkiv";
const MINIMUM_MACOS: &str = "11.0";
/// Read by the desktop app's log header; see `apps/desktop/src/launch.rs`.
const GIT_HASH_ENV: &str = "LYSARKIV_BUILD_GIT_HASH";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    install: bool,
    cargo_arguments: Vec<String>,
}

impl Options {
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments;
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--install" => options.install = true,
                "--" => options.cargo_arguments.extend(arguments.by_ref()),
                other => return Err(format!("unknown bundle-mac argument `{other}`")),
            }
        }
        Ok(options)
    }
}

/// Values written into `Info.plist`.
struct BundleInfo<'a> {
    version: &'a str,
    git_hash: &'a str,
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    if !cfg!(target_os = "macos") {
        return Err("bundle-mac builds a macOS app and only runs on macOS".into());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask is not inside the workspace")?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let git_hash = git_hash(root);
    let version = env!("CARGO_PKG_VERSION");

    eprintln!("building {PACKAGE} {version} ({git_hash}) in release mode");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(root)
        .args(["build", "--release", "--locked", "--package", PACKAGE])
        .args(&options.cargo_arguments)
        .env(GIT_HASH_ENV, &git_hash)
        .status()?;
    if !status.success() {
        return Err(format!("cargo build failed ({status})").into());
    }
    let bundle_dir = target.join("bundle");
    let app = bundle_dir.join(format!("{APP_NAME}.app"));
    let staging = bundle_dir.join(format!(".{APP_NAME}.app.partial"));
    remove_if_present(&staging)?;
    assemble(
        &staging,
        &Parts {
            binary: &target.join("release").join(EXECUTABLE),
            docs: &root.join("docs"),
            assets: &root.join("assets"),
        },
        &BundleInfo {
            version,
            git_hash: &git_hash,
        },
    )?;
    remove_if_present(&app)?;
    fs::rename(&staging, &app)?;
    println!("built {}", app.display());

    if options.install {
        let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
        let applications = Path::new(&home).join("Applications");
        fs::create_dir_all(&applications)?;
        let installed = applications.join(format!("{APP_NAME}.app"));
        remove_if_present(&installed)?;
        let status = Command::new("ditto").arg(&app).arg(&installed).status()?;
        if !status.success() {
            return Err(format!("ditto failed ({status})").into());
        }
        println!("installed {}", installed.display());
    }
    println!(
        "open it with: open \"{}\"",
        if options.install {
            format!("$HOME/Applications/{APP_NAME}.app")
        } else {
            app.display().to_string()
        }
    );
    Ok(())
}

/// What goes into the bundle besides its metadata.
struct Parts<'a> {
    /// The app's executable.
    binary: &'a Path,
    /// The repository's `docs`, for the offline help.
    docs: &'a Path,
    /// The repository's `assets`, for the notices of the fonts the app
    /// embeds.
    assets: &'a Path,
}

fn assemble(app: &Path, parts: &Parts, info: &BundleInfo) -> Result<(), Box<dyn Error>> {
    let contents = app.join("Contents");
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    fs::create_dir_all(&macos)?;
    fs::create_dir_all(&resources)?;
    fs::copy(parts.binary, macos.join(EXECUTABLE))
        .map_err(|error| format!("copy {}: {error}", parts.binary.display()))?;
    help::write(parts.docs, &resources.join("Help"))?;
    // The app embeds Inter and Phosphor's icons (#264); their licences ask
    // for their notices alongside.
    let licenses = resources.join("Licenses");
    fs::create_dir_all(&licenses)?;
    for (from, name) in [
        ("fonts/inter/OFL.txt", "Inter-OFL.txt"),
        ("icons/phosphor/LICENSE", "Phosphor-MIT.txt"),
    ] {
        let from = parts.assets.join(from);
        fs::copy(&from, licenses.join(name))
            .map_err(|error| format!("copy {}: {error}", from.display()))?;
    }
    fs::write(contents.join("Info.plist"), info_plist(info))?;
    fs::write(contents.join("PkgInfo"), "APPL????")?;
    fs::write(resources.join("AppIcon.icns"), icon::icns()?)?;
    Ok(())
}

fn info_plist(info: &BundleInfo) -> String {
    let entries = [
        ("CFBundleDevelopmentRegion", "en".to_string()),
        ("CFBundleDisplayName", APP_NAME.to_string()),
        ("CFBundleExecutable", EXECUTABLE.to_string()),
        (
            "CFBundleGetInfoString",
            format!(
                "{} ({}), unsigned local build, not for distribution",
                info.version, info.git_hash
            ),
        ),
        ("CFBundleIconFile", "AppIcon".to_string()),
        ("CFBundleIdentifier", BUNDLE_ID.to_string()),
        ("CFBundleInfoDictionaryVersion", "6.0".to_string()),
        ("CFBundleName", APP_NAME.to_string()),
        ("CFBundlePackageType", "APPL".to_string()),
        ("CFBundleShortVersionString", info.version.to_string()),
        ("CFBundleVersion", info.git_hash.to_string()),
        (
            "LSApplicationCategoryType",
            "public.app-category.photography".to_string(),
        ),
        ("LSMinimumSystemVersion", MINIMUM_MACOS.to_string()),
        ("NSPrincipalClass", "NSApplication".to_string()),
    ];
    let mut plist = String::from(concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" ",
        "\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
        "<plist version=\"1.0\">\n<dict>\n",
    ));
    for (key, value) in entries {
        plist.push_str(&format!(
            "\t<key>{key}</key>\n\t<string>{}</string>\n",
            xml_escape(&value)
        ));
    }
    plist.push_str(
        "\t<key>CFBundleDocumentTypes</key>
\t<array><dict>
\t\t<key>CFBundleTypeName</key><string>Lysarkiv Archive</string>
\t\t<key>CFBundleTypeRole</key><string>Editor</string>
\t\t<key>LSHandlerRank</key><string>Owner</string>
\t\t<key>LSItemContentTypes</key><array><string>io.github.lysarkiv.archive</string></array>
\t\t<key>LSTypeIsPackage</key><true/>
\t</dict></array>
\t<key>UTExportedTypeDeclarations</key>
\t<array><dict>
\t\t<key>UTTypeIdentifier</key><string>io.github.lysarkiv.archive</string>
\t\t<key>UTTypeDescription</key><string>Lysarkiv Archive</string>
\t\t<key>UTTypeConformsTo</key><array><string>com.apple.package</string></array>
\t\t<key>UTTypeTagSpecification</key><dict>
\t\t\t<key>public.filename-extension</key><array><string>lysarkiv</string></array>
\t\t</dict>
\t</dict></array>
\t<key>NSHighResolutionCapable</key>
\t<true/>
</dict>
</plist>
",
    );
    plist
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `git rev-parse --short` of HEAD, with `-dirty` for uncommitted tracked
/// changes, or `unknown` without git.
fn git_hash(root: &Path) -> String {
    let git = |arguments: &[&str]| {
        Command::new("git")
            .current_dir(root)
            .args(arguments)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let Some(hash) = git(&["rev-parse", "--short=10", "HEAD"]).filter(|hash| !hash.is_empty())
    else {
        return "unknown".to_string();
    };
    match git(&["status", "--porcelain", "--untracked-files=no"]) {
        Some(changes) if changes.is_empty() => hash,
        _ => format!("{hash}-dirty"),
    }
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Options, String> {
        Options::parse(arguments.iter().map(|argument| argument.to_string()))
    }

    #[test]
    fn options_accept_install_and_forward_cargo_arguments() {
        assert_eq!(parse(&[]), Ok(Options::default()));
        assert_eq!(
            parse(&["--install", "--", "--features", "diagnostics-overlay"]),
            Ok(Options {
                install: true,
                cargo_arguments: vec!["--features".into(), "diagnostics-overlay".into()],
            })
        );
        assert!(parse(&["--release"]).is_err());
    }

    #[test]
    fn info_plist_names_the_bundle_version_and_git_hash() {
        let plist = info_plist(&BundleInfo {
            version: "0.1.0",
            git_hash: "abc<123>&",
        });
        for expected in [
            "<key>CFBundleDisplayName</key>\n\t<string>Lysarkiv</string>",
            "<key>CFBundleName</key>\n\t<string>Lysarkiv</string>",
            "<key>CFBundleIdentifier</key>\n\t<string>io.github.lysarkiv.lysarkiv</string>",
            "<key>CFBundleExecutable</key>\n\t<string>lysarkiv</string>",
            "<key>CFBundleShortVersionString</key>\n\t<string>0.1.0</string>",
            "<key>CFBundleVersion</key>\n\t<string>abc&lt;123&gt;&amp;</string>",
            "<key>CFBundleIconFile</key>\n\t<string>AppIcon</string>",
        ] {
            assert!(plist.contains(expected), "missing {expected}\n{plist}");
        }
        assert!(plist.ends_with("</dict>\n</plist>\n"));
    }

    #[test]
    fn macos_opens_lysarkiv_packages_as_documents() {
        let plist = info_plist(&BundleInfo {
            version: "0.1.0",
            git_hash: "abc",
        });
        for expected in [
            "<key>LSItemContentTypes</key><array><string>io.github.lysarkiv.archive</string></array>",
            "<key>UTTypeIdentifier</key><string>io.github.lysarkiv.archive</string>",
            "<key>UTTypeConformsTo</key><array><string>com.apple.package</string></array>",
            "<key>public.filename-extension</key><array><string>lysarkiv</string></array>",
        ] {
            assert!(plist.contains(expected), "missing {expected}");
        }
    }

    #[test]
    fn assembled_bundle_has_the_macos_layout() {
        let scratch = std::env::temp_dir().join(format!("xtask-bundle-{}", std::process::id()));
        remove_if_present(&scratch).unwrap();
        fs::create_dir_all(&scratch).unwrap();
        let binary = scratch.join("binary");
        fs::write(&binary, b"not really a binary").unwrap();
        let app = scratch.join("Test.app");
        assemble(
            &app,
            &Parts {
                binary: &binary,
                docs: &Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs"),
                assets: &Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets"),
            },
            &BundleInfo {
                version: "0.1.0",
                git_hash: "abc",
            },
        )
        .unwrap();
        for file in [
            "Contents/MacOS/lysarkiv",
            "Contents/Resources/Help/user-guide.html",
            "Contents/Resources/Help/keyboard-shortcuts.html",
            "Contents/Resources/Help/img/develop.jpg",
            "Contents/Info.plist",
            "Contents/PkgInfo",
            "Contents/Resources/AppIcon.icns",
            "Contents/Resources/Licenses/Inter-OFL.txt",
            "Contents/Resources/Licenses/Phosphor-MIT.txt",
        ] {
            assert!(app.join(file).is_file(), "{file}");
        }
        remove_if_present(&scratch).unwrap();
    }
}
