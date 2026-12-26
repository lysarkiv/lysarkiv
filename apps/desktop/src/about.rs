use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use photo_workflow_desktop_ui::about::{
    AboutPage, AboutWindow, Appearance as AboutAppearance, NoticeRow, NoticeSection,
};
use serde_json::{Value, json};
use slint::winit_030::WinitWindowAccessor;
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::commands::{CommandSpec, ParamKind, ParamSpec};
use crate::film::store::FilmAcknowledgements;
use crate::{AppWindow, Appearance, Commands, Editor};

pub(crate) mod native_menu;

const RUST_NOTICES: &str = include_str!(concat!(env!("OUT_DIR"), "/desktop-notices.txt"));
const GPL: &str = include_str!("../../../LICENSE");

thread_local! {
    static WINDOW: RefCell<Option<slint::Weak<AboutWindow>>> = const { RefCell::new(None) };
}

fn row(name: &str, summary: &str, url: &str) -> NoticeRow {
    NoticeRow {
        name: name.into(),
        summary: summary.into(),
        url: url.into(),
        ..NoticeRow::default()
    }
}

fn disclosure(name: &str, summary: &str, details: &str) -> NoticeRow {
    NoticeRow {
        details: details.into(),
        ..row(name, summary, "")
    }
}

fn section(heading: &str, rows: Vec<NoticeRow>) -> NoticeSection {
    NoticeSection {
        heading: heading.into(),
        rows: ModelRc::new(VecModel::from(rows)),
    }
}

fn film_notice(pack: &FilmAcknowledgements) -> NoticeRow {
    let mut blocks = vec![pack.id.clone()];
    blocks.extend(pack.credits.iter().cloned());
    blocks.extend(pack.files.iter().map(|file| {
        format!("{}\n{}\n{}", file.name, file.attribution, file.details)
            .trim_end()
            .to_owned()
    }));
    disclosure(&pack.name, "Installed film pack", &blocks.join("\n\n"))
}

fn acknowledgements(packs: &[FilmAcknowledgements]) -> ModelRc<NoticeSection> {
    let mut film = vec![row(
        "spektrafilm by Andrea Volpato",
        "The film simulation is based on spektrafilm (GPL-3.0-only).",
        "https://github.com/andreavolpato/spektrafilm",
    )];
    film.extend(packs.iter().map(film_notice));

    let mut groups = BTreeMap::<&str, Vec<&str>>::new();
    for line in RUST_NOTICES.lines() {
        let (package, licence) = line
            .split_once('\t')
            .expect("generated package and licence");
        groups.entry(licence).or_default().push(package);
    }
    ModelRc::new(VecModel::from(vec![
        section("Film look", film),
        section(
            "RAW decoding",
            vec![row("rawler", "LGPL-2.1", "https://crates.io/crates/rawler")],
        ),
        section(
            "User interface",
            vec![row(
                "Slint",
                "GPL-3.0-only in this build",
                "https://slint.dev/",
            )],
        ),
        section(
            "Fonts and icons",
            vec![
                row(
                    "Inter",
                    "SIL Open Font License 1.1",
                    "https://rsms.me/inter/",
                ),
                row("Phosphor Icons", "MIT", "https://phosphoricons.com/"),
            ],
        ),
        section(
            "Database",
            vec![row("SQLite", "Public domain", "https://sqlite.org/")],
        ),
        section(
            &format!("Open-source libraries ({})", RUST_NOTICES.lines().count()),
            groups
                .into_iter()
                .map(|(licence, packages)| {
                    disclosure(
                        licence,
                        &format!(
                            "{} {}",
                            packages.len(),
                            if packages.len() == 1 {
                                "library"
                            } else {
                                "libraries"
                            }
                        ),
                        &packages.join("\n"),
                    )
                })
                .collect(),
        ),
    ]))
}

fn licence() -> ModelRc<NoticeSection> {
    ModelRc::new(VecModel::from(vec![
        section(
            "Lysarkiv",
            vec![
                row("Copyright", "Copyright © Lysarkiv contributors.", ""),
                row(
                    "Licensing terms",
                    "The Lysarkiv project is licensed under GPL-3.0-or-later. This app build is licensed under GPL-3.0-only because it uses Slint under that licence.",
                    "",
                ),
                row(
                    "Source code",
                    "Get the source for this version from whoever supplied the app. If you built it yourself, the source is in your checkout.",
                    "",
                ),
            ],
        ),
        section(
            "Licence texts",
            vec![
                disclosure("GNU General Public License, version 3", "", GPL.trim_end()),
                disclosure(
                    "Inter",
                    "SIL Open Font License 1.1",
                    include_str!("../../../assets/fonts/inter/OFL.txt").trim(),
                ),
                disclosure(
                    "Phosphor Icons",
                    "MIT",
                    include_str!("../../../assets/icons/phosphor/LICENSE").trim(),
                ),
            ],
        ),
    ]))
}

fn page_text(sections: ModelRc<NoticeSection>) -> String {
    let mut blocks = Vec::new();
    for section in sections.iter() {
        blocks.push(section.heading.to_string());
        for row in section.rows.iter() {
            blocks.push(
                [row.name, row.summary, row.url, row.details]
                    .iter()
                    .filter(|line| !line.is_empty())
                    .map(SharedString::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }
    blocks.join("\n\n")
}

pub fn window() -> Option<AboutWindow> {
    WINDOW.with(|slot| slot.borrow().as_ref()?.upgrade())
}

pub(crate) fn close() -> Result<(), String> {
    if let Some(window) = window() {
        window.hide().map_err(|error| error.to_string())?;
    }
    WINDOW.with(|slot| *slot.borrow_mut() = None);
    Ok(())
}

fn show(app: &AppWindow, editor: &Weak<Editor>, page: Option<AboutPage>) -> Result<(), String> {
    let packs = editor
        .upgrade()
        .map(|editor| editor.films.borrow().acknowledgements())
        .unwrap_or_default();
    if let Some(window) = window() {
        window.set_acknowledgements(acknowledgements(&packs));
        if let Some(page) = page {
            window.set_page(page);
        }
        window
            .window()
            .with_winit_window(|window| window.focus_window());
        return Ok(());
    }

    let window = AboutWindow::new().map_err(|error| error.to_string())?;
    window.set_version(env!("CARGO_PKG_VERSION").into());
    window.set_build(
        option_env!("LYSARKIV_BUILD_GIT_HASH")
            .or(option_env!("PWL_BUILD_GIT_HASH"))
            .filter(|hash| !hash.is_empty() && *hash != "unknown")
            .unwrap_or("development")
            .into(),
    );
    window.set_acknowledgements(acknowledgements(&packs));
    window.set_licence(licence());
    window.set_page(page.unwrap_or(AboutPage::Overview));
    let appearance = app.global::<Appearance>();
    let dialog_appearance = window.global::<AboutAppearance>();
    // About has its own compiled UI and theme enum, but uses the same palette.
    if appearance.get_theme() == crate::Theme::Warm {
        dialog_appearance.set_theme(photo_workflow_desktop_ui::about::Theme::Warm);
    }
    dialog_appearance.set_larger_text(appearance.get_larger_text());
    window.on_dismiss(|| {
        if let Err(error) = close() {
            eprintln!("close About: {error}");
        }
    });
    window.window().on_close_requested(|| {
        WINDOW.with(|slot| *slot.borrow_mut() = None);
        CloseRequestResponse::HideWindow
    });
    let weak_app = app.as_weak();
    let weak_window = window.as_weak();
    window.on_copy_page(move || {
        let (Some(app), Some(window)) = (weak_app.upgrade(), weak_window.upgrade()) else {
            return;
        };
        let text = match window.get_page() {
            AboutPage::Overview => format!("Lysarkiv\n{}", window.get_build_label()),
            AboutPage::Acknowledgements => page_text(window.get_acknowledgements()),
            AboutPage::Licence => page_text(window.get_licence()),
        };
        crate::clipboard::set_text(&app, &text);
    });
    let weak_window = window.as_weak();
    window.on_open_link(move |url| {
        let Some(window) = weak_window.upgrade() else {
            return;
        };
        let opener = if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else {
            "xdg-open"
        };
        let result = std::process::Command::new(opener).arg(url.as_str()).spawn();
        window.set_link_error(match result {
            Ok(_) => SharedString::default(),
            Err(error) => format!("Could not open {url}: {error}").into(),
        });
    });
    let weak = app.as_weak();
    window.on_app_action(move |action| {
        let Some(app) = weak.upgrade() else { return };
        if action != "app.about"
            && let Err(error) = close()
        {
            eprintln!("close About: {error}");
            return;
        }
        app.global::<Commands>().invoke_run(action, "".into());
    });
    window.show().map_err(|error| error.to_string())?;
    WINDOW.with(|slot| *slot.borrow_mut() = Some(window.as_weak()));
    Ok(())
}

pub(crate) fn install(app: &AppWindow, editor: &Rc<Editor>) {
    let registry = &editor.commands;
    let weak = app.as_weak();
    let editor = Rc::downgrade(editor);
    registry.register(
        CommandSpec::new(
            "app.about",
            "About Lysarkiv",
            "Shows version, build and credits.",
        )
        .menu("Lysarkiv")
        .param(ParamSpec::optional(
            "shown",
            ParamKind::Bool,
            "Show or close About.",
        ))
        .param(ParamSpec::optional(
            "notices",
            ParamKind::Bool,
            "Show acknowledgements (legacy option).",
        ))
        .param(ParamSpec::optional(
            "page",
            ParamKind::choice(&["overview", "acknowledgements", "licence"]),
            "Choose which About page to show.",
        )),
        || true,
        move |_, params| {
            if params.bool("shown") == Some(false) {
                return close();
            }
            let app = weak.upgrade().ok_or("The main window is closed")?;
            let page = match params.text("page") {
                Some("overview") => Some(AboutPage::Overview),
                Some("acknowledgements") => Some(AboutPage::Acknowledgements),
                Some("licence") => Some(AboutPage::Licence),
                Some(page) => return Err(format!("Unknown About page: {page}")),
                None => params.bool("notices").map(|notices| {
                    if notices {
                        AboutPage::Acknowledgements
                    } else {
                        AboutPage::Overview
                    }
                }),
            };
            show(&app, &editor, page)
        },
    );
}

pub(crate) fn inspect() -> Value {
    let Some(window) = window() else {
        return json!({ "open": false });
    };
    let acknowledgements = window.get_acknowledgements();
    let headings: Vec<_> = acknowledgements
        .iter()
        .map(|section| section.heading.to_string())
        .collect();
    let film_rows: Vec<_> = acknowledgements
        .row_data(0)
        .map_or_else(Vec::new, |section| {
            section
                .rows
                .iter()
                .map(|row| row.name.to_string())
                .collect()
        });
    json!({
        "open": true,
        "showing_notices": window.get_page() == AboutPage::Acknowledgements,
        "page": match window.get_page() {
            AboutPage::Overview => "overview",
            AboutPage::Acknowledgements => "acknowledgements",
            AboutPage::Licence => "licence",
        },
        "logo_visible": window.get_logo_visible(),
        "version": window.get_version().as_str(),
        "build": window.get_build().as_str(),
        "runtime_notices": RUST_NOTICES.lines().count(),
        "acknowledgement_headings": headings,
        "film_rows": film_rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::film::store::FilmFileCredit;

    #[test]
    fn acknowledgements_list_installed_film_packs() {
        let pack = FilmAcknowledgements {
            id: "starter-1.0.0".to_owned(),
            name: "Starter films".to_owned(),
            credits: vec!["Profiles from spektrafilm.".to_owned()],
            files: vec![FilmFileCredit {
                name: "Example stock".into(),
                attribution: "Licence not confirmed; for your own use.".into(),
                details: "profiles/a.json\nModified for Lysarkiv.".into(),
            }],
        };
        let text = page_text(acknowledgements(&[pack]));
        assert!(text.contains(
            "Starter films\nInstalled film pack\nstarter-1.0.0\n\nProfiles from spektrafilm."
        ));
        assert!(text.contains("Example stock\nLicence not confirmed; for your own use.\nprofiles/a.json\nModified for Lysarkiv."));
        assert!(!page_text(acknowledgements(&[])).contains("Installed film pack"));
    }
}
